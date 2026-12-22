//! recSky desktop app: the Tauri shell around `recsky-capture` and `recsky-recorder`.
//!
//! The page calls the commands below and listens to these events:
//! - `rec:status` ([`RecStatus`]): every phase change and ~20 times a second while recording;
//! - `rec:stopped` ([`Stopped`]): a recording finished;
//! - `rec:recovered` ([`Recovered`] list): startup recovery (or recovery after a folder change) ended;
//! - `rec:close-requested`: the window was closed while recording; the page asks and may call
//!   `stop_and_quit`;
//! - `tr:status` and `tr:finished`: the transcription queue (see [`transcription`]).
//!
//! Transcription runs in `recsky-transcriber`, a separate process the queue starts one job at a
//! time. A finished recording is queued after Stop when the setting is on, and so is one repaired
//! after a crash; jobs a quit interrupted go on at the next start.
//!
//! The recording lives in this process, not in the page: WebKitGTK runs the page in its own
//! process, so a page crash does not stop the recording. Closing the window, SIGTERM and SIGINT
//! finish the files before the app quits.

mod library;
mod recording;
mod settings;
mod transcription;
mod window;

use library::{RecordingSummary, Recovered};
use recording::{Phase, RecStatus, Recorder, Stopped};
use recsky_capture::AudioSystem;
use recsky_recorder::SessionOptions;
use recsky_transcribe::{Queue, QueueStatus};
use serde::Serialize;
use settings::Settings;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, WindowEvent};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

const MAIN: &str = "main";
const RECENT_DEFAULT: usize = 10;

struct Core {
    config_dir: PathBuf,
    settings: Mutex<Settings>,
    /// Why the settings file could not be used, shown once in the window.
    settings_error: Mutex<Option<String>>,
    recorder: Arc<Recorder>,
    /// The last recovery's result; `None` while it runs.
    recovered: Mutex<Option<Vec<Recovered>>>,
    queue: Arc<Queue>,
    probe: transcription::ProbeCache,
}

type Shared = Arc<Core>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Everything the window needs on load.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppState {
    settings: Settings,
    /// The folder recordings go to (the default one when none was chosen).
    root: String,
    status: RecStatus,
    transcription: QueueStatus,
    recovered: Option<Vec<Recovered>>,
    settings_error: Option<String>,
    config_dir: String,
    version: &'static str,
}

impl Core {
    fn state(&self) -> AppState {
        let settings = lock(&self.settings).clone();
        AppState {
            root: settings.root().display().to_string(),
            settings,
            status: self.recorder.status(),
            transcription: self.queue.status(),
            recovered: lock(&self.recovered).clone(),
            settings_error: lock(&self.settings_error).clone(),
            config_dir: self.config_dir.display().to_string(),
            version: env!("CARGO_PKG_VERSION"),
        }
    }

    fn root(&self) -> PathBuf {
        lock(&self.settings).root()
    }

    /// Saves new settings; a new recordings folder gets a recovery pass of its own.
    fn update_settings(&self, app: &AppHandle, new: Settings) -> Result<(), String> {
        let old_root = self.root();
        settings::save(&self.config_dir, &new).map_err(|e| {
            format!(
                "Could not save {}: {e}",
                self.config_dir.join(settings::SETTINGS_FILE).display()
            )
        })?;
        let new_root = new.root();
        *lock(&self.settings) = new;
        if new_root != old_root {
            start_recovery(app.clone(), new_root);
        }
        Ok(())
    }
}

/// Repairs recordings a crash left in `root`, in the background, then tells the window. Then the
/// transcription queue takes back its unfinished jobs and, when transcription is automatic, the
/// repaired recordings.
fn start_recovery(app: AppHandle, root: PathBuf) {
    if let Some(core) = app.try_state::<Shared>() {
        *lock(&core.recovered) = None;
    }
    std::thread::spawn(move || {
        let outcome = library::recover(&root);
        for r in &outcome {
            match &r.error {
                None => eprintln!("recsky: recovered {} ({:.1} s)", r.dir, r.duration_sec),
                Some(e) => eprintln!("recsky: recovery of {} failed: {e}", r.dir),
            }
        }
        if let Some(core) = app.try_state::<Shared>() {
            *lock(&core.recovered) = Some(outcome.clone());
            let resumed = core.queue.resume(&root);
            if resumed > 0 {
                eprintln!("recsky: {resumed} unfinished transcription(s) queued again");
            }
            if lock(&core.settings).transcription.auto {
                for dir in library::recovered_dirs(&outcome) {
                    if let Err(e) = core.queue.enqueue(&dir, false) {
                        eprintln!("recsky: {e}");
                    }
                }
            }
        }
        let _ = app.emit("rec:recovered", outcome);
    });
}

#[tauri::command]
fn get_state(core: State<'_, Shared>) -> AppState {
    core.state()
}

/// The sound server, outputs, inputs and application streams.
#[tauri::command]
async fn probe_audio() -> Result<AudioSystem, String> {
    tauri::async_runtime::spawn_blocking(recsky_capture::probe)
        .await
        .map_err(err)?
        .map_err(err)
}

#[tauri::command]
fn save_settings(
    app: AppHandle,
    core: State<'_, Shared>,
    settings: Settings,
) -> Result<AppState, String> {
    core.update_settings(&app, settings)?;
    Ok(core.state())
}

/// The standard folder picker; the chosen folder becomes the recordings root.
#[tauri::command]
async fn pick_folder(app: AppHandle, core: State<'_, Shared>) -> Result<AppState, String> {
    let core = Arc::clone(&core);
    let start = core.root();
    let dialog_app = app.clone();
    let picked = tauri::async_runtime::spawn_blocking(move || {
        let start = nearest_existing(&start);
        let mut dialog = dialog_app
            .dialog()
            .file()
            .set_title("Папка для записей")
            .set_directory(start);
        if let Some(w) = dialog_app.get_webview_window(MAIN) {
            dialog = dialog.set_parent(&w);
        }
        dialog
            .blocking_pick_folder()
            .and_then(|p| p.into_path().ok())
    })
    .await
    .map_err(err)?;
    if let Some(root) = picked {
        let mut s = lock(&core.settings).clone();
        s.root = Some(root);
        core.update_settings(&app, s)?;
    }
    Ok(core.state())
}

fn nearest_existing(path: &Path) -> PathBuf {
    path.ancestors()
        .find(|p| p.is_dir())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("/"))
}

#[tauri::command]
async fn start_recording(core: State<'_, Shared>) -> Result<RecStatus, String> {
    let (root, plans) = {
        let s = lock(&core.settings);
        (s.root(), s.track_plans()?)
    };
    let recorder = Arc::clone(&core.recorder);
    tauri::async_runtime::spawn_blocking(move || recorder.start(SessionOptions::new(root, plans)))
        .await
        .map_err(err)?
}

#[tauri::command]
async fn stop_recording(
    app: AppHandle,
    core: State<'_, Shared>,
) -> Result<Option<Stopped>, String> {
    let recorder = Arc::clone(&core.recorder);
    let stopped = tauri::async_runtime::spawn_blocking(move || recorder.stop())
        .await
        .map_err(err)??;
    if let Some(s) = &stopped {
        let _ = app.emit("rec:stopped", s);
        if lock(&core.settings).transcription.auto {
            core.queue.enqueue(Path::new(&s.dir), false)?;
        }
    }
    Ok(stopped)
}

/// Finishes the recording, then quits: the answer to `rec:close-requested`.
#[tauri::command]
async fn stop_and_quit(app: AppHandle, core: State<'_, Shared>) -> Result<(), String> {
    let recorder = Arc::clone(&core.recorder);
    tauri::async_runtime::spawn_blocking(move || recorder.stop_when_settled())
        .await
        .map_err(err)?;
    app.exit(0);
    Ok(())
}

#[tauri::command]
async fn list_recordings(
    core: State<'_, Shared>,
    limit: Option<usize>,
) -> Result<Vec<RecordingSummary>, String> {
    let root = core.root();
    tauri::async_runtime::spawn_blocking(move || {
        library::list_recent(&root, limit.unwrap_or(RECENT_DEFAULT))
    })
    .await
    .map_err(err)
}

/// Opens a folder in the file manager: the recordings root or a recording inside it.
#[tauri::command]
fn open_folder(app: AppHandle, core: State<'_, Shared>, path: String) -> Result<(), String> {
    let root = core.root();
    let dir = library::inside_root(&root, Path::new(&path))
        .ok_or_else(|| format!("Not a folder inside {}: {path}", root.display()))?;
    app.opener()
        .open_path(dir.display().to_string(), None::<&str>)
        .map_err(err)
}

/// Models, the models folder and the GPUs the transcriber sees.
#[tauri::command]
async fn transcription_info(
    core: State<'_, Shared>,
) -> Result<transcription::TranscriptionInfo, String> {
    let core = Arc::clone(&core);
    tauri::async_runtime::spawn_blocking(move || transcription::info(&core.probe))
        .await
        .map_err(err)
}

/// Queues a recording; `fresh` starts over instead of going on from an unfinished run.
#[tauri::command]
fn transcribe(core: State<'_, Shared>, dir: String, fresh: bool) -> Result<QueueStatus, String> {
    let dir = recording_dir(&core, &dir)?;
    core.queue.enqueue(&dir, fresh)?;
    Ok(core.queue.status())
}

#[tauri::command]
fn cancel_transcription(core: State<'_, Shared>, dir: String) -> Result<QueueStatus, String> {
    let dir = recording_dir(&core, &dir)?;
    core.queue.cancel(&dir);
    Ok(core.queue.status())
}

/// Opens `transcript.txt` of a recording in the default text editor.
#[tauri::command]
fn open_transcript(app: AppHandle, core: State<'_, Shared>, dir: String) -> Result<(), String> {
    let file = recording_dir(&core, &dir)?.join(recsky_transcribe::transcript::TRANSCRIPT_TXT);
    if !file.is_file() {
        return Err(format!("{} is not there yet", file.display()));
    }
    app.opener()
        .open_path(file.display().to_string(), None::<&str>)
        .map_err(err)
}

/// What [`delete_audio`] did, over all the folders asked for.
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct DeletedAudio {
    deleted: usize,
    freed_bytes: u64,
    errors: Vec<DeleteError>,
}

#[derive(Serialize)]
struct DeleteError {
    dir: String,
    error: String,
}

/// Deletes the audio of these recordings for good and keeps their texts. The window passes exactly
/// the folders the user confirmed; one that cannot be deleted does not stop the others.
#[tauri::command]
async fn delete_audio(core: State<'_, Shared>, dirs: Vec<String>) -> Result<DeletedAudio, String> {
    let core = Arc::clone(&core);
    tauri::async_runtime::spawn_blocking(move || {
        let mut out = DeletedAudio::default();
        for dir in dirs {
            match free_recording_dir(&core, &dir).and_then(|d| library::delete_audio(&d)) {
                Ok(freed) => {
                    out.deleted += 1;
                    out.freed_bytes += freed;
                }
                Err(error) => out.errors.push(DeleteError { dir, error }),
            }
        }
        out
    })
    .await
    .map_err(err)
}

/// Deletes a recording's whole folder for good: audio, text and metadata.
#[tauri::command]
async fn delete_recording(core: State<'_, Shared>, dir: String) -> Result<(), String> {
    let core = Arc::clone(&core);
    tauri::async_runtime::spawn_blocking(move || {
        let path = free_recording_dir(&core, &dir)?;
        library::delete_recording(&core.root(), &path)
    })
    .await
    .map_err(err)?
}

/// A recording folder that is neither waiting for transcription nor being transcribed.
fn free_recording_dir(core: &Core, dir: &str) -> Result<PathBuf, String> {
    let path = recording_dir(core, dir)?;
    let q = core.queue.status();
    let busy = q
        .current
        .iter()
        .map(|c| &c.dir)
        .chain(&q.waiting)
        .any(|d| std::fs::canonicalize(d).is_ok_and(|d| d == path));
    if busy {
        return Err("запись в очереди расшифровки, сначала отмените её".into());
    }
    Ok(path)
}

/// A recording folder inside the recordings root.
fn recording_dir(core: &Core, dir: &str) -> Result<PathBuf, String> {
    let root = core.root();
    library::inside_root(&root, Path::new(dir))
        .filter(|d| d.join(recsky_recorder::metadata::METADATA_FILE).is_file())
        .ok_or_else(|| format!("Not a recording inside {}: {dir}", root.display()))
}

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(MAIN) {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

/// SIGTERM and SIGINT (logout, `kill`, Ctrl+C in a terminal) finish the recording, then quit.
fn quit_on_signals(app: AppHandle, recorder: Arc<Recorder>) {
    use signal_hook::consts::{SIGINT, SIGTERM};
    match signal_hook::iterator::Signals::new([SIGTERM, SIGINT]) {
        Ok(mut signals) => {
            std::thread::spawn(move || {
                if let Some(sig) = signals.forever().next() {
                    eprintln!("recsky: signal {sig}, finishing the recording");
                    if let Some(s) = recorder.stop_when_settled() {
                        eprintln!("recsky: saved {}", s.dir);
                    }
                    app.exit(0);
                }
            });
        }
        Err(e) => eprintln!("recsky: signals not handled: {e}"),
    }
}

pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main(app)
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let config_dir = settings::config_dir();
            let (settings, settings_error) = settings::load(&config_dir);
            if let Some(e) = &settings_error {
                eprintln!("recsky: {e}");
            }
            let handle = app.handle().clone();
            let recorder = Arc::new(Recorder::new(Arc::new(move |s: &RecStatus| {
                let _ = handle.emit("rec:status", s);
            })));
            let root = settings.root();
            let queue = transcription::start(app.handle());
            app.manage::<Shared>(Arc::new(Core {
                config_dir,
                settings: Mutex::new(settings),
                settings_error: Mutex::new(settings_error),
                recorder: Arc::clone(&recorder),
                recovered: Mutex::new(None),
                queue,
                probe: Default::default(),
            }));
            start_recovery(app.handle().clone(), root);
            quit_on_signals(app.handle().clone(), recorder);
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let core = window.state::<Shared>();
                if core.recorder.phase() != Phase::Idle {
                    api.prevent_close();
                    let _ = window.emit("rec:close-requested", ());
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_state,
            probe_audio,
            save_settings,
            pick_folder,
            start_recording,
            stop_recording,
            stop_and_quit,
            list_recordings,
            open_folder,
            transcription_info,
            transcribe,
            cancel_transcription,
            open_transcript,
            delete_audio,
            delete_recording,
            window::window_start_drag,
            window::window_get_size,
            window::window_set_size,
            window::window_toggle_max,
            window::window_minimize,
            window::window_close
        ])
        .build(tauri::generate_context!())
        .expect("recSky failed to start");
    app.run(|app, event| {
        // Whatever ends the app, the recording is finished first.
        if let RunEvent::Exit = event {
            if let Some(core) = app.try_state::<Shared>() {
                if core.recorder.phase() != Phase::Idle {
                    core.recorder.stop_when_settled();
                }
            }
        }
    });
}
