//! One recording's transcription, start to finish.
//!
//! 1. Lock the folder (`.transcribing.lock`) and mark `transcription.status` in `metadata.json`.
//! 2. Ask `recsky-transcriber probe` for GPUs, pick the device and the model, download models.
//! 3. Run `recsky-transcriber run`. Every chunk it reports is appended to
//!    `.transcript.partial.jsonl` and synced, so a crash of the transcriber or of the app loses at
//!    most the chunk in progress: the next run starts each track where the last chunk ended.
//! 4. If the GPU run fails (ggml aborts when video memory runs out), go on on the CPU.
//! 5. Cut the chunks into sentences, merge the tracks and write `transcript.json` and
//!    `transcript.txt`; then drop the partial file.

use crate::models::{self, ModelInfo};
use crate::protocol::{Device, Event, Job, JobTrack, Language, Probe, Segment};
use crate::transcript::{self, Piece, Sentence, TrackInfo, Transcript};
use recsky_recorder::{metadata, try_lock, Metadata, Status, TrackMeta};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub const PARTIAL_FILE: &str = ".transcript.partial.jsonl";
pub const LOCK_FILE: &str = ".transcribing.lock";
pub const LOG_FILE: &str = ".transcriber.log";
/// The key of [`TranscriptionMeta`] in `metadata.json`.
pub const META_KEY: &str = "transcription";
pub const TRANSCRIBER: &str = "recsky-transcriber";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrStatus {
    Queued,
    Running,
    Done,
    Failed,
    Cancelled,
}

/// `transcription` in `metadata.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptionMeta {
    pub status: TrStatus,
    /// RFC 3339, local time.
    pub updated_at: String,
    pub language: Language,
    pub model: Option<String>,
    pub backend: Option<String>,
    pub device: Option<String>,
    /// The languages in the transcript, most used first.
    #[serde(default)]
    pub languages: Vec<String>,
    pub error: Option<String>,
    /// How long the last run took.
    pub elapsed_sec: Option<f64>,
}

impl TranscriptionMeta {
    pub fn new(status: TrStatus, language: Language) -> Self {
        Self {
            status,
            updated_at: now(),
            language,
            model: None,
            backend: None,
            device: None,
            languages: Vec::new(),
            error: None,
            elapsed_sec: None,
        }
    }
}

fn now() -> String {
    chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
}

pub fn read_state(meta: &Metadata) -> Option<TranscriptionMeta> {
    meta.extra
        .get(META_KEY)
        .and_then(|v| serde_json::from_value(v.clone()).ok())
}

/// Rewrites `transcription` in the folder's `metadata.json`.
pub fn update_state(
    dir: &Path,
    f: impl FnOnce(Option<TranscriptionMeta>) -> TranscriptionMeta,
) -> io::Result<TranscriptionMeta> {
    let mut meta = metadata::read(dir)?;
    let mut state = f(read_state(&meta));
    state.updated_at = now();
    meta.extra.insert(
        META_KEY.into(),
        serde_json::to_value(&state).map_err(io::Error::other)?,
    );
    metadata::write(dir, &meta)?;
    Ok(state)
}

/// What a job runs with: the user's settings and where things are.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub language: Language,
    pub device: Device,
    /// A model id from [`models::MODELS`]; `None` takes the default for the device.
    pub model: Option<String>,
    pub transcriber: PathBuf,
    pub models_dir: PathBuf,
    pub threads: Option<i32>,
    /// Drop the chunks a previous, unfinished run left and start over.
    pub fresh: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    Preparing,
    Downloading,
    Loading,
    Transcribing,
    Writing,
}

/// Where a job is, for the window.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub stage: Stage,
    /// Audio done and in total, over all tracks.
    pub done_sec: f64,
    pub total_sec: f64,
    /// While downloading: the file and its bytes.
    pub download: Option<Download>,
    pub model: Option<String>,
    pub backend: Option<String>,
    pub device: Option<String>,
    /// Why the GPU was given up, when it was.
    pub fallback: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Download {
    pub file: String,
    pub done: u64,
    pub total: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub languages: Vec<String>,
    pub model: String,
    pub backend: String,
    pub device: String,
    pub sentences: usize,
    pub elapsed_sec: f64,
}

#[derive(Debug, thiserror::Error)]
pub enum JobError {
    #[error("this recording is being transcribed by another process")]
    Busy,
    #[error("this recording is still being recorded")]
    Recording,
    #[error("the recording has no audio")]
    NoAudio,
    #[error("cancelled")]
    Cancelled,
    #[error("{0}")]
    Failed(String),
}

impl From<io::Error> for JobError {
    fn from(e: io::Error) -> Self {
        JobError::Failed(e.to_string())
    }
}

/// `$RECSKY_TRANSCRIBER`, else `recsky-transcriber` next to the running program, else on `PATH`.
pub fn find_transcriber() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("RECSKY_TRANSCRIBER").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(p));
    }
    if let Some(p) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join(TRANSCRIBER)))
        .filter(|p| p.is_file())
    {
        return Some(p);
    }
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|d| d.join(TRANSCRIBER))
            .find(|p| p.is_file())
    })
}

/// The GPUs the transcriber sees.
pub fn probe(transcriber: &Path) -> Result<Probe, JobError> {
    let out = Command::new(transcriber)
        .arg("probe")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| {
            JobError::Failed(format!(
                "could not run {}: {e}. Build it with `cargo build -p recsky-transcriber`",
                transcriber.display()
            ))
        })?;
    if !out.status.success() {
        return Err(JobError::Failed(format!(
            "{} probe failed: {}",
            transcriber.display(),
            out.status
        )));
    }
    serde_json::from_slice(&out.stdout)
        .map_err(|e| JobError::Failed(format!("{TRANSCRIBER} probe: {e}")))
}

/// One line of `.transcript.partial.jsonl`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum PartialLine {
    Chunk {
        file: String,
        start: f64,
        end: f64,
        lang: String,
        model: String,
        backend: String,
        device: String,
        segments: Vec<Segment>,
    },
    TrackDone {
        file: String,
    },
}

/// What earlier runs finished. A torn last line (a crash mid-write) is skipped.
#[derive(Default)]
struct Partial {
    lines: Vec<PartialLine>,
}

impl Partial {
    fn load(dir: &Path) -> Self {
        let lines = fs::read_to_string(dir.join(PARTIAL_FILE))
            .map(|s| {
                s.lines()
                    .filter_map(|l| serde_json::from_str(l).ok())
                    .collect()
            })
            .unwrap_or_default();
        Self { lines }
    }

    fn track_done(&self, file: &str) -> bool {
        self.lines
            .iter()
            .any(|l| matches!(l, PartialLine::TrackDone { file: f } if f == file))
    }

    /// Where the next run starts this track: the end of its last chunk.
    fn resume_at(&self, file: &str) -> f64 {
        self.lines
            .iter()
            .filter_map(|l| match l {
                PartialLine::Chunk { file: f, end, .. } if f == file => Some(*end),
                _ => None,
            })
            .fold(0.0, f64::max)
    }
}

struct PartialWriter {
    file: File,
}

impl PartialWriter {
    fn open(dir: &Path) -> io::Result<Self> {
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(PARTIAL_FILE))?;
        Ok(Self { file })
    }

    fn append(&mut self, line: &PartialLine) -> io::Result<()> {
        let mut s = serde_json::to_string(line).map_err(io::Error::other)?;
        s.push('\n');
        self.file.write_all(s.as_bytes())?;
        self.file.sync_data()
    }
}

/// Transcribes the recording in `dir`. `on` hears every step; `cancel` stops the job between
/// steps and kills the transcriber.
pub fn run(
    dir: &Path,
    opts: &Options,
    on: &mut dyn FnMut(&Progress),
    cancel: &AtomicBool,
) -> Result<Outcome, JobError> {
    let _lock = try_lock(&dir.join(LOCK_FILE))?.ok_or(JobError::Busy)?;
    let meta = metadata::read(dir)?;
    if meta.status == Status::Recording {
        return Err(JobError::Recording);
    }
    let tracks: Vec<TrackMeta> = meta
        .tracks
        .iter()
        .filter(|t| t.frames > 0 && dir.join(&t.file).is_file())
        .cloned()
        .collect();
    if tracks.is_empty() {
        return Err(JobError::NoAudio);
    }
    if opts.fresh {
        let _ = fs::remove_file(dir.join(PARTIAL_FILE));
    }
    update_state(dir, |old| {
        let mut s = old.unwrap_or_else(|| TranscriptionMeta::new(TrStatus::Running, opts.language));
        s.status = TrStatus::Running;
        s.language = opts.language;
        s.error = None;
        s
    })?;
    let started = Instant::now();
    let result = run_locked(dir, &tracks, opts, on, cancel);
    let elapsed = started.elapsed().as_secs_f64();
    let _ = update_state(dir, |old| {
        let mut s = old.unwrap_or_else(|| TranscriptionMeta::new(TrStatus::Running, opts.language));
        s.elapsed_sec = Some(elapsed);
        match &result {
            Ok(o) => {
                s.status = TrStatus::Done;
                s.model = Some(o.model.clone());
                s.backend = Some(o.backend.clone());
                s.device = Some(o.device.clone());
                s.languages = o.languages.clone();
                s.error = None;
            }
            Err(JobError::Cancelled) => s.status = TrStatus::Cancelled,
            Err(e) => {
                s.status = TrStatus::Failed;
                s.error = Some(e.to_string());
            }
        }
        s
    });
    // Still holding the lock: a process that opens the file now fails to lock it and gives up.
    let _ = fs::remove_file(dir.join(LOCK_FILE));
    result.map(|mut o| {
        o.elapsed_sec = elapsed;
        o
    })
}

fn run_locked(
    dir: &Path,
    tracks: &[TrackMeta],
    opts: &Options,
    on: &mut dyn FnMut(&Progress),
    cancel: &AtomicBool,
) -> Result<Outcome, JobError> {
    let total_sec: f64 = tracks.iter().map(|t| t.duration_sec).sum();
    let mut progress = Progress {
        stage: Stage::Preparing,
        done_sec: 0.0,
        total_sec,
        download: None,
        model: None,
        backend: None,
        device: None,
        fallback: None,
    };
    on(&progress);
    let probe = probe(&opts.transcriber)?;
    let mut gpu = match opts.device {
        Device::Cpu => false,
        Device::Auto => probe.preferred_gpu.is_some(),
        Device::Gpu => {
            if probe.gpus.is_empty() {
                return Err(JobError::Failed(if probe.gpu_build {
                    "no GPU found; choose the CPU in the settings".into()
                } else {
                    format!("{TRANSCRIBER} was built without GPU support (feature `vulkan`)")
                }));
            }
            true
        }
    };
    let gpu_device = match opts.device {
        Device::Gpu => probe.preferred_gpu.or(probe.gpus.first().map(|g| g.index)),
        _ => probe.preferred_gpu,
    };
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(JobError::Cancelled);
        }
        let model = pick_model(opts, gpu)?;
        progress.model = Some(model.id.to_string());
        let vad_path = fetch(&opts.models_dir, &models::VAD, &mut progress, on, cancel)?;
        let model_path = fetch(&opts.models_dir, model, &mut progress, on, cancel)?;

        let partial = Partial::load(dir);
        let job_tracks: Vec<JobTrack> = tracks
            .iter()
            .filter(|t| !partial.track_done(&t.file))
            .map(|t| JobTrack {
                file: t.file.clone(),
                path: dir.join(&t.file),
                start_sec: partial.resume_at(&t.file),
            })
            .collect();
        if job_tracks.is_empty() {
            break;
        }
        let job = Job {
            model: model_path,
            vad_model: vad_path,
            language: opts.language,
            gpu,
            gpu_device: if gpu { gpu_device } else { None },
            threads: opts.threads,
            tracks: job_tracks,
        };
        progress.stage = Stage::Loading;
        progress.download = None;
        progress.done_sec = done_sec(tracks, &partial);
        on(&progress);
        match follow(dir, opts, &job, tracks, &mut progress, on, cancel) {
            Ok(()) => break,
            Err(JobError::Failed(why)) if gpu => {
                // Next round: the same job on the CPU, from where the GPU stopped.
                gpu = false;
                progress.fallback = Some(why);
                progress.backend = None;
                progress.device = None;
            }
            Err(e) => return Err(e),
        }
    }
    progress.stage = Stage::Writing;
    on(&progress);
    let t = build(dir, tracks, opts.language)?;
    write_atomic(
        &dir.join(transcript::TRANSCRIPT_JSON),
        &serde_json::to_vec_pretty(&t).map_err(io::Error::other)?,
    )?;
    write_atomic(
        &dir.join(transcript::TRANSCRIPT_TXT),
        transcript::render_txt(&t).as_bytes(),
    )?;
    let _ = fs::remove_file(dir.join(PARTIAL_FILE));
    Ok(Outcome {
        languages: t.languages.clone(),
        model: t.model.clone(),
        backend: t.backend.clone(),
        device: t.device.clone(),
        sentences: t.sentences.len(),
        elapsed_sec: 0.0,
    })
}

fn pick_model(opts: &Options, gpu: bool) -> Result<&'static ModelInfo, JobError> {
    match &opts.model {
        Some(id) => models::find(id).ok_or_else(|| JobError::Failed(format!("unknown model {id}"))),
        None => Ok(models::find(if gpu {
            models::GPU_DEFAULT
        } else {
            models::CPU_DEFAULT
        })
        .expect("defaults are in the catalog")),
    }
}

fn fetch(
    dir: &Path,
    m: &ModelInfo,
    progress: &mut Progress,
    on: &mut dyn FnMut(&Progress),
    cancel: &AtomicBool,
) -> Result<PathBuf, JobError> {
    if models::is_present(dir, m) {
        return Ok(models::path(dir, m));
    }
    progress.stage = Stage::Downloading;
    let mut report = |done: u64, total: u64| {
        progress.download = Some(Download {
            file: m.file.to_string(),
            done,
            total,
        });
        on(progress);
    };
    models::ensure(dir, m, &mut report, cancel).map_err(|e| match e {
        models::DownloadError::Cancelled { .. } => JobError::Cancelled,
        e => JobError::Failed(e.to_string()),
    })
}

/// Audio done over all tracks: whole finished tracks plus each other track up to its last chunk.
fn done_sec(tracks: &[TrackMeta], partial: &Partial) -> f64 {
    tracks
        .iter()
        .map(|t| {
            if partial.track_done(&t.file) {
                t.duration_sec
            } else {
                partial.resume_at(&t.file).min(t.duration_sec)
            }
        })
        .sum()
}

/// Runs the transcriber on `job` until it ends; chunks go to the partial file as they come.
fn follow(
    dir: &Path,
    opts: &Options,
    job: &Job,
    tracks: &[TrackMeta],
    progress: &mut Progress,
    on: &mut dyn FnMut(&Progress),
    cancel: &AtomicBool,
) -> Result<(), JobError> {
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(LOG_FILE))?;
    let mut cmd = Command::new(&opts.transcriber);
    cmd.arg("run")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(log);
    // SAFETY: prctl is async-signal-safe. The transcriber gets SIGTERM when the thread that
    // started it ends, so quitting the app (or killing it) does not leave it running.
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
    let mut child = cmd.spawn().map_err(|e| {
        JobError::Failed(format!(
            "could not start {}: {e}",
            opts.transcriber.display()
        ))
    })?;
    {
        let mut stdin = child.stdin.take().expect("piped stdin");
        let json = serde_json::to_vec(job).map_err(io::Error::other)?;
        if let Err(e) = stdin.write_all(&json) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(JobError::Failed(format!(
                "{TRANSCRIBER} did not take the job: {e}"
            )));
        }
    }
    let stdout = child.stdout.take().expect("piped stdout");
    let (tx, rx) = mpsc::channel::<String>();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });

    let mut writer = PartialWriter::open(dir)?;
    // Per track: the audio done in this run, on top of what the partial file had.
    let mut at: Vec<(String, f64)> = job
        .tracks
        .iter()
        .map(|t| (t.file.clone(), t.start_sec))
        .collect();
    let base_done: f64 = tracks
        .iter()
        .filter(|t| !job.tracks.iter().any(|j| j.file == t.file))
        .map(|t| t.duration_sec)
        .sum();
    let mut done = false;
    let mut error: Option<String> = None;
    let (mut model, mut backend, mut device) = (String::new(), String::new(), String::new());
    loop {
        let line = match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(l) => l,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if cancel.load(Ordering::SeqCst) {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = reader.join();
                    return Err(JobError::Cancelled);
                }
                continue;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        let Ok(event) = serde_json::from_str::<Event>(&line) else {
            continue;
        };
        let mut moved = false;
        match event {
            Event::Ready {
                backend: b,
                device: d,
                model: m,
                ..
            } => {
                // The transcriber names the file; metadata and the UI speak in model ids.
                let id = models::MODELS
                    .iter()
                    .find(|x| x.file == m)
                    .map(|x| x.id.to_string());
                (model, backend, device) = (id.unwrap_or(m), b, d);
                progress.stage = Stage::Transcribing;
                progress.backend = Some(backend.clone());
                progress.device = Some(device.clone());
                moved = true;
            }
            Event::Track { .. } => {}
            Event::Chunk {
                file,
                start,
                end,
                lang,
                segments,
                ..
            } => {
                writer.append(&PartialLine::Chunk {
                    file: file.clone(),
                    start,
                    end,
                    lang,
                    model: model.clone(),
                    backend: backend.clone(),
                    device: device.clone(),
                    segments,
                })?;
                advance(&mut at, &file, end);
                moved = true;
            }
            Event::Progress { file, sec } => {
                advance(&mut at, &file, sec);
                moved = true;
            }
            Event::TrackDone { file } => {
                writer.append(&PartialLine::TrackDone { file: file.clone() })?;
                if let Some(t) = tracks.iter().find(|t| t.file == file) {
                    advance(&mut at, &file, t.duration_sec);
                }
                moved = true;
            }
            Event::Done => done = true,
            Event::Error { message } => error = Some(message),
        }
        if moved {
            progress.done_sec = base_done
                + at.iter()
                    .map(|(f, s)| {
                        let dur = tracks
                            .iter()
                            .find(|t| &t.file == f)
                            .map_or(*s, |t| t.duration_sec);
                        s.min(dur)
                    })
                    .sum::<f64>();
            on(progress);
        }
    }
    let status = child.wait()?;
    let _ = reader.join();
    if done && status.success() {
        return Ok(());
    }
    Err(JobError::Failed(error.unwrap_or_else(|| {
        format!(
            "{TRANSCRIBER} stopped ({status}) on {}; see {}",
            if backend.is_empty() {
                "start"
            } else {
                &backend
            },
            dir.join(LOG_FILE).display()
        )
    })))
}

fn advance(at: &mut [(String, f64)], file: &str, sec: f64) {
    if let Some((_, s)) = at.iter_mut().find(|(f, _)| f == file) {
        *s = s.max(sec);
    }
}

/// The transcript from the partial file: sentences per track, then all tracks by time.
fn build(dir: &Path, tracks: &[TrackMeta], language: Language) -> Result<Transcript, JobError> {
    let partial = Partial::load(dir);
    let mut sentences: Vec<Sentence> = Vec::new();
    let mut infos = Vec::new();
    let (mut models_used, mut backends, mut devices) = (Vec::new(), Vec::new(), Vec::new());
    let note = |v: &mut Vec<String>, x: &str| {
        if !x.is_empty() && !v.iter().any(|y| y == x) {
            v.push(x.to_string());
        }
    };
    for t in tracks {
        let speaker = transcript::speaker_for(t.kind).to_string();
        infos.push(TrackInfo {
            file: t.file.clone(),
            kind: t.kind,
            speaker: speaker.clone(),
        });
        let mut chunks: Vec<&PartialLine> = partial
            .lines
            .iter()
            .filter(|l| matches!(l, PartialLine::Chunk { file, .. } if *file == t.file))
            .collect();
        chunks.sort_by(|a, b| chunk_start(a).total_cmp(&chunk_start(b)));
        let mut pieces = Vec::new();
        for c in chunks {
            if let PartialLine::Chunk {
                lang,
                segments,
                model,
                backend,
                device,
                ..
            } = c
            {
                note(&mut models_used, model);
                note(&mut backends, backend);
                note(&mut devices, device);
                pieces.extend(segments.iter().map(|s| Piece {
                    start: s.start,
                    end: s.end,
                    text: s.text.clone(),
                    lang: lang.clone(),
                }));
            }
        }
        sentences.extend(
            transcript::sentences(&pieces)
                .into_iter()
                .map(|p| Sentence {
                    start: p.start,
                    end: p.end,
                    text: p.text,
                    lang: p.lang,
                    speaker: speaker.clone(),
                    track: t.file.clone(),
                }),
        );
    }
    sentences.sort_by(|a, b| a.start.total_cmp(&b.start));
    Ok(Transcript {
        version: transcript::FORMAT_VERSION,
        created_at: now(),
        language,
        languages: transcript::languages(&sentences),
        model: models_used.join(" + "),
        backend: backends.join(" + "),
        device: devices.join(" + "),
        tracks: infos,
        sentences,
    })
}

fn chunk_start(l: &PartialLine) -> f64 {
    match l {
        PartialLine::Chunk { start, .. } => *start,
        PartialLine::TrackDone { .. } => 0.0,
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.tmp"));
    let mut f = File::create(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    fs::rename(&tmp, path)
}
