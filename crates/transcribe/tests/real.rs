//! The real `recsky-transcriber` on `tests/fixtures/ru-en.wav`: Russian, then English, in one VAD
//! chunk. Ignored by default: it needs the transcriber built and the models downloaded.
//!
//! ```text
//! cargo build -p recsky-transcriber --features vulkan
//! rec models --download large-v3-turbo-q5_0 && rec models --download small
//! cargo test -p recsky-transcribe --test real -- --ignored --test-threads=1
//! ```
//!
//! `$RECSKY_TRANSCRIBER` and `$RECSKY_MODELS` point elsewhere. The GPU test takes a few seconds,
//! the CPU one about a minute (language detection runs the encoder once per phrase there).

use recsky_recorder::metadata::{self, AppMeta, Metadata, Status, TrackKind, TrackMeta};
use recsky_transcribe::job::{self, Options};
use recsky_transcribe::models::{self, ModelInfo};
use recsky_transcribe::transcript::{Transcript, TRANSCRIPT_JSON, TRANSCRIPT_TXT};
use recsky_transcribe::{Device, Language};
use serde_json::{Map, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

const FIXTURE_FRAMES: u64 = 296_000; // 18.5 s at 16 kHz

fn transcriber() -> PathBuf {
    let path = std::env::var_os("RECSKY_TRANSCRIBER")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/recsky-transcriber")
        });
    assert!(
        path.is_file(),
        "no transcriber at {}: cargo build -p recsky-transcriber --features vulkan",
        path.display()
    );
    path
}

fn need(model: &ModelInfo) {
    let dir = models::models_dir();
    assert!(
        models::is_present(&dir, model),
        "no {} in {}: rec models --download {}",
        model.file,
        dir.display(),
        model.id
    );
}

/// A recording whose only track (system audio) is the fixture.
fn recording(tmp: &Path) -> PathBuf {
    let dir = tmp.join("Recordings/2026/12/08/12-00-00");
    fs::create_dir_all(&dir).unwrap();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ru-en.wav");
    fs::copy(fixture, dir.join("system-audio.wav")).unwrap();
    let meta = Metadata {
        version: metadata::FORMAT_VERSION,
        id: "2026/12/08/12-00-00".into(),
        title: None,
        status: Status::Completed,
        started_at: "2026-12-08T12:00:00+02:00".into(),
        ended_at: Some("2026-12-08T12:00:19+02:00".into()),
        duration_sec: 18.5,
        tracks: vec![TrackMeta {
            kind: TrackKind::System,
            file: "system-audio.wav".into(),
            source: Value::Null,
            device: "fixture".into(),
            rate: 16_000,
            channels: 1,
            frames: FIXTURE_FRAMES,
            duration_sec: 18.5,
            first_sample_sec: Some(0.0),
            padded_frames: 0,
            clipped_chunks: 0,
            error: None,
            extra: Map::new(),
        }],
        events: Vec::new(),
        app: AppMeta::current(),
        extra: Map::new(),
    };
    metadata::write(&dir, &meta).unwrap();
    dir
}

fn transcribe(device: Device) -> (job::Outcome, Transcript, String) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = recording(tmp.path());
    let opts = Options {
        language: Language::Auto,
        device,
        model: None,
        transcriber: transcriber(),
        models_dir: models::models_dir(),
        threads: None,
        fresh: false,
    };
    let out = job::run(&dir, &opts, &mut |_| {}, &AtomicBool::new(false)).unwrap();
    let json: Transcript =
        serde_json::from_slice(&fs::read(dir.join(TRANSCRIPT_JSON)).unwrap()).unwrap();
    let txt = fs::read_to_string(dir.join(TRANSCRIPT_TXT)).unwrap();
    eprintln!(
        "{} on {} ({}) in {:.1} s:\n{txt}",
        out.model, out.device, out.backend, out.elapsed_sec
    );
    (out, json, txt)
}

/// Each half comes out in its own language and script.
fn check_both_languages(out: &job::Outcome, t: &Transcript, txt: &str) {
    assert!(
        out.languages.contains(&"ru".to_string()),
        "{:?}",
        out.languages
    );
    assert!(
        out.languages.contains(&"en".to_string()),
        "{:?}",
        out.languages
    );
    assert!(
        txt.to_lowercase().contains("таинствен"),
        "the Russian half is missing:\n{txt}"
    );
    assert!(
        txt.contains("Holmes"),
        "the English half is missing:\n{txt}"
    );
    for s in &t.sentences {
        let cyrillic = s
            .text
            .chars()
            .any(|c| ('а'..='я').contains(&c.to_lowercase().next().unwrap()));
        match s.lang.as_str() {
            "ru" => assert!(cyrillic, "a Russian sentence not in Cyrillic: {}", s.text),
            "en" => assert!(!cyrillic, "an English sentence in Cyrillic: {}", s.text),
            other => panic!("unexpected language {other}: {}", s.text),
        }
    }
}

#[test]
#[ignore = "needs recsky-transcriber built with Vulkan, a GPU and large-v3-turbo-q5_0"]
fn fixture_on_the_gpu() {
    need(models::find(models::GPU_DEFAULT).unwrap());
    need(&models::VAD);
    let (out, t, txt) = transcribe(Device::Gpu);
    assert_eq!(out.backend, "vulkan");
    assert_eq!(out.model, models::GPU_DEFAULT);
    check_both_languages(&out, &t, &txt);
}

#[test]
#[ignore = "needs recsky-transcriber and the small model; about a minute"]
fn fixture_on_the_cpu() {
    need(models::find(models::CPU_DEFAULT).unwrap());
    need(&models::VAD);
    let (out, t, txt) = transcribe(Device::Cpu);
    assert_eq!(out.backend, "cpu");
    assert_eq!(out.model, models::CPU_DEFAULT);
    check_both_languages(&out, &t, &txt);
}
