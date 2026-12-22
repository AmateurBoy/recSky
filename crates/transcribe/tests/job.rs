//! The job runner against `fake-transcriber.py`: the real protocol and process handling, no
//! whisper. Covers the GPU-to-CPU fallback, resuming after a crash, cancelling and the queue.

use recsky_recorder::metadata::{self, AppMeta, Metadata, Status, TrackKind, TrackMeta};
use recsky_transcribe::job::{self, Options, TrStatus, PARTIAL_FILE};
use recsky_transcribe::models::{self, ModelInfo};
use recsky_transcribe::transcript::Transcript;
use recsky_transcribe::{Device, JobError, Language, Queue, QueueEvent};
use serde_json::{Map, Value};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

struct Lab {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    models: PathBuf,
    log: PathBuf,
    transcriber: PathBuf,
}

/// A recordings root with one recording (system audio and microphone, 30 s each), models that
/// look downloaded (sparse files of the right size), and the fake transcriber in `mode`.
fn lab(mode: &str) -> (Lab, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Recordings");
    let dir = root.join("2026/12/08/12-00-00");
    fs::create_dir_all(&dir).unwrap();
    let track = |kind, file: &str| {
        fs::write(dir.join(file), b"RIFF").unwrap();
        TrackMeta {
            kind,
            file: file.into(),
            source: Value::Null,
            device: "test".into(),
            rate: 48_000,
            channels: 1,
            frames: 30 * 48_000,
            duration_sec: 30.0,
            first_sample_sec: Some(0.0),
            padded_frames: 0,
            clipped_chunks: 0,
            error: None,
            extra: Map::new(),
        }
    };
    let meta = Metadata {
        version: metadata::FORMAT_VERSION,
        id: "2026/12/08/12-00-00".into(),
        title: None,
        status: Status::Completed,
        started_at: "2026-12-08T12:00:00+02:00".into(),
        ended_at: Some("2026-12-08T12:00:30+02:00".into()),
        duration_sec: 30.0,
        tracks: vec![
            track(TrackKind::System, "system-audio.wav"),
            track(TrackKind::Microphone, "microphone.wav"),
        ],
        events: Vec::new(),
        app: AppMeta::current(),
        extra: Map::new(),
    };
    metadata::write(&dir, &meta).unwrap();

    let models = tmp.path().join("models");
    fs::create_dir_all(&models).unwrap();
    let sparse = |m: &ModelInfo| {
        File::create(models::path(&models, m))
            .unwrap()
            .set_len(m.size)
            .unwrap()
    };
    sparse(&models::VAD);
    sparse(models::find(models::GPU_DEFAULT).unwrap());
    sparse(models::find(models::CPU_DEFAULT).unwrap());

    let log = tmp.path().join("jobs.jsonl");
    let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake-transcriber.py");
    let transcriber = tmp.path().join("recsky-transcriber");
    fs::write(
        &transcriber,
        format!(
            "#!/bin/sh\nFAKE_MODE={mode} FAKE_LOG='{}' exec python3 '{}' \"$@\"\n",
            log.display(),
            fake.display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&transcriber, fs::Permissions::from_mode(0o755)).unwrap();
    (
        Lab {
            _tmp: tmp,
            root,
            models,
            log,
            transcriber,
        },
        dir,
    )
}

impl Lab {
    fn options(&self) -> Options {
        Options {
            language: Language::Auto,
            device: Device::Auto,
            model: None,
            transcriber: self.transcriber.clone(),
            models_dir: self.models.clone(),
            threads: None,
            fresh: false,
        }
    }

    /// The jobs the fake received, in order.
    fn jobs(&self) -> Vec<Value> {
        fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn set_mode(&self, mode: &str) {
        let s = fs::read_to_string(&self.transcriber).unwrap();
        let start = s.find("FAKE_MODE=").unwrap() + "FAKE_MODE=".len();
        let end = start + s[start..].find(' ').unwrap();
        fs::write(
            &self.transcriber,
            format!("{}{mode}{}", &s[..start], &s[end..]),
        )
        .unwrap();
    }
}

fn transcript(dir: &Path) -> Transcript {
    serde_json::from_slice(&fs::read(dir.join("transcript.json")).unwrap()).unwrap()
}

fn state(dir: &Path) -> job::TranscriptionMeta {
    job::read_state(&metadata::read(dir).unwrap()).unwrap()
}

fn start_secs(job: &Value) -> Vec<(String, f64)> {
    job["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            (
                t["file"].as_str().unwrap().to_string(),
                t["startSec"].as_f64().unwrap(),
            )
        })
        .collect()
}

#[test]
fn transcribes_both_tracks_into_one_transcript() {
    let (lab, dir) = lab("ok");
    let mut stages = Vec::new();
    let out = job::run(
        &dir,
        &lab.options(),
        &mut |p| stages.push(p.stage),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(out.backend, "vulkan");
    assert_eq!(out.model, "large-v3-turbo-q5_0");
    assert_eq!(out.sentences, 6);

    let jobs = lab.jobs();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0]["gpu"], true);
    // The discrete GPU, not the integrated one listed first.
    assert_eq!(jobs[0]["gpuDevice"], 1);

    let t = transcript(&dir);
    assert_eq!(t.sentences.len(), 6);
    let first: Vec<(f64, &str, &str)> = t
        .sentences
        .iter()
        .take(2)
        .map(|s| (s.start, s.speaker.as_str(), s.text.as_str()))
        .collect();
    assert_eq!(
        first,
        vec![(1.0, "Собеседники", "Phrase 0."), (1.0, "Я", "Фраза 0.")]
    );
    assert_eq!(t.languages.len(), 2);
    let txt = fs::read_to_string(dir.join("transcript.txt")).unwrap();
    assert!(
        txt.starts_with("[00:00:01] Собеседники: Phrase 0.\n[00:00:01] Я: Фраза 0.\n"),
        "{txt}"
    );
    assert!(!dir.join(PARTIAL_FILE).exists());

    let s = state(&dir);
    assert_eq!(s.status, TrStatus::Done);
    assert_eq!(s.backend.as_deref(), Some("vulkan"));
    assert!(s.elapsed_sec.is_some());
    assert_eq!(stages.first(), Some(&recsky_transcribe::Stage::Preparing));
    assert_eq!(stages.last(), Some(&recsky_transcribe::Stage::Writing));
}

#[test]
fn a_gpu_crash_goes_on_on_the_cpu_from_the_last_chunk() {
    let (lab, dir) = lab("crash-gpu");
    let out = job::run(&dir, &lab.options(), &mut |_| {}, &AtomicBool::new(false)).unwrap();
    let jobs = lab.jobs();
    assert_eq!(jobs.len(), 2);
    assert_eq!(jobs[1]["gpu"], false);
    assert!(jobs[1]["model"]
        .as_str()
        .unwrap()
        .ends_with("ggml-small.bin"));
    assert_eq!(
        start_secs(&jobs[1]),
        vec![
            ("system-audio.wav".to_string(), 10.0),
            ("microphone.wav".to_string(), 0.0)
        ]
    );
    assert_eq!(out.backend, "vulkan + cpu");
    let t = transcript(&dir);
    assert_eq!(t.sentences.len(), 6);
    assert!(fs::read_to_string(dir.join(".transcriber.log"))
        .unwrap()
        .contains("fake abort"));
}

#[test]
fn a_failed_run_resumes_where_it_stopped() {
    let (lab, dir) = lab("die");
    let opts = Options {
        device: Device::Cpu,
        ..lab.options()
    };
    let e = job::run(&dir, &opts, &mut |_| {}, &AtomicBool::new(false)).unwrap_err();
    assert!(matches!(e, JobError::Failed(_)), "{e}");
    assert_eq!(state(&dir).status, TrStatus::Failed);
    assert!(state(&dir).error.is_some());
    assert!(dir.join(PARTIAL_FILE).exists());

    lab.set_mode("ok");
    job::run(&dir, &opts, &mut |_| {}, &AtomicBool::new(false)).unwrap();
    let jobs = lab.jobs();
    assert_eq!(
        start_secs(&jobs[1])[0],
        ("system-audio.wav".to_string(), 10.0)
    );
    assert_eq!(transcript(&dir).sentences.len(), 6);
    assert_eq!(state(&dir).status, TrStatus::Done);

    // A fresh run ignores what is left and starts over.
    lab.set_mode("die");
    let _ = job::run(&dir, &opts, &mut |_| {}, &AtomicBool::new(false));
    lab.set_mode("ok");
    let fresh = Options {
        fresh: true,
        ..opts
    };
    job::run(&dir, &fresh, &mut |_| {}, &AtomicBool::new(false)).unwrap();
    assert_eq!(start_secs(lab.jobs().last().unwrap())[0].1, 0.0);
}

#[test]
fn cancelling_kills_the_transcriber() {
    let (lab, dir) = lab("slow");
    let cancel = Arc::new(AtomicBool::new(false));
    let c = Arc::clone(&cancel);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        c.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    let t = Instant::now();
    let e = job::run(&dir, &lab.options(), &mut |_| {}, &cancel).unwrap_err();
    assert!(matches!(e, JobError::Cancelled));
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    assert_eq!(state(&dir).status, TrStatus::Cancelled);
}

#[test]
fn a_second_process_on_the_same_recording_is_refused() {
    let (lab, dir) = lab("ok");
    let _held = recsky_recorder::try_lock(&dir.join(job::LOCK_FILE))
        .unwrap()
        .unwrap();
    // flock is per open file: a second open in this process conflicts like another process.
    let e = job::run(&dir, &lab.options(), &mut |_| {}, &AtomicBool::new(false)).unwrap_err();
    assert!(matches!(e, JobError::Busy));
}

#[test]
fn the_queue_runs_jobs_and_survives_a_restart() {
    let (lab, dir) = lab("ok");
    // As if the app had quit with the job queued.
    job::update_state(&dir, |_| {
        job::TranscriptionMeta::new(TrStatus::Queued, Language::Auto)
    })
    .unwrap();
    let (tx, rx) = mpsc::channel();
    let opts = lab.options();
    let q = Queue::start(
        move || Ok(opts.clone()),
        move |e| {
            let _ = tx.send(e);
        },
    );
    assert_eq!(q.resume(&lab.root), 1);
    assert_eq!(q.enqueue(&dir, false), Ok(false), "already queued");
    let finished = loop {
        match rx.recv_timeout(Duration::from_secs(20)).unwrap() {
            QueueEvent::Finished(f) => break f,
            QueueEvent::Status(_) => {}
        }
    };
    assert!(finished.ok, "{:?}", finished.error);
    assert_eq!(state(&dir).status, TrStatus::Done);
    assert_eq!(q.status().current, None);
    assert_eq!(q.resume(&lab.root), 0, "nothing left to resume");
}

#[test]
fn the_queue_refuses_a_recording_without_audio() {
    let (lab, dir) = lab("ok");
    for f in ["system-audio.wav", "microphone.wav"] {
        fs::remove_file(dir.join(f)).unwrap();
    }
    let before = fs::read(dir.join(metadata::METADATA_FILE)).unwrap();
    let opts = lab.options();
    let q = Queue::start(move || Ok(opts.clone()), |_| {});
    assert!(q.enqueue(&dir, false).is_err());
    assert!(q.status().waiting.is_empty());
    assert_eq!(
        fs::read(dir.join(metadata::METADATA_FILE)).unwrap(),
        before,
        "no `queued` mark is left behind"
    );
}
