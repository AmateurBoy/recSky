//! Transcription in the app: the queue from `recsky-transcribe`, fed after Stop, after crash
//! recovery and on demand, plus what the window shows about models and GPUs.
//!
//! Events: `tr:status` ([`QueueStatus`]) on every change and up to 4 times a second while a job
//! runs; `tr:finished` ([`Finished`]) when a job ends.
//!
//! [`QueueStatus`]: recsky_transcribe::QueueStatus
//! [`Finished`]: recsky_transcribe::Finished

use crate::{lock, Shared};
use recsky_transcribe::protocol::Probe;
use recsky_transcribe::{find_transcriber, job, models, Options, Queue, QueueEvent};
use serde::Serialize;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager};

const NOT_FOUND: &str = "recsky-transcriber не найден рядом с приложением. Соберите его: \
     `cargo build -p recsky-transcriber --features vulkan` (или без `--features vulkan` для CPU)";

/// Starts the queue's worker. Jobs read the settings when they start, so a change applies to the
/// next job.
pub fn start(app: &AppHandle) -> Arc<Queue> {
    let for_options = app.clone();
    let for_events = app.clone();
    Queue::start(
        move || options(&for_options),
        move |e| match e {
            QueueEvent::Status(s) => {
                let _ = for_events.emit("tr:status", s);
            }
            QueueEvent::Finished(f) => {
                match (&f.outcome, &f.error) {
                    (Some(o), _) => eprintln!(
                        "recsky: transcribed {} in {:.1} s on {} ({})",
                        f.dir, o.elapsed_sec, o.device, o.model
                    ),
                    (None, Some(e)) => eprintln!("recsky: transcription of {}: {e}", f.dir),
                    (None, None) => {}
                }
                let _ = for_events.emit("tr:finished", f);
            }
        },
    )
}

fn options(app: &AppHandle) -> Result<Options, String> {
    let core = app
        .try_state::<Shared>()
        .ok_or("the app is still starting")?;
    let t = lock(&core.settings).transcription.clone();
    let transcriber = find_transcriber().ok_or_else(|| NOT_FOUND.to_string())?;
    Ok(Options {
        language: t.language,
        device: t.device,
        model: t.model,
        transcriber,
        models_dir: models::models_dir(),
        threads: None,
        fresh: false,
    })
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelEntry {
    pub id: &'static str,
    pub title: &'static str,
    pub size_bytes: u64,
    /// Downloaded already; otherwise the first job that needs it downloads it.
    pub present: bool,
}

/// Models, where they are, and the GPUs the transcriber sees.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptionInfo {
    pub models: Vec<ModelEntry>,
    pub models_dir: String,
    pub gpu_default: &'static str,
    pub cpu_default: &'static str,
    pub transcriber: Option<String>,
    pub probe: Option<Probe>,
    /// Why there is no probe.
    pub error: Option<String>,
}

/// The GPUs do not change while the app runs: ask the transcriber once.
#[derive(Default)]
pub struct ProbeCache(Mutex<Option<Result<Probe, String>>>);

pub fn info(cache: &ProbeCache) -> TranscriptionInfo {
    let dir = models::models_dir();
    let transcriber = find_transcriber();
    let probe = match &transcriber {
        None => Err(NOT_FOUND.to_string()),
        Some(t) => {
            let mut c = lock(&cache.0);
            c.get_or_insert_with(|| job::probe(t).map_err(|e| e.to_string()))
                .clone()
        }
    };
    TranscriptionInfo {
        models: models::MODELS
            .iter()
            .map(|m| ModelEntry {
                id: m.id,
                title: m.title,
                size_bytes: m.size,
                present: models::is_present(&dir, m),
            })
            .collect(),
        models_dir: dir.display().to_string(),
        gpu_default: models::GPU_DEFAULT,
        cpu_default: models::CPU_DEFAULT,
        transcriber: transcriber.map(|t| t.display().to_string()),
        error: probe.as_ref().err().cloned(),
        probe: probe.ok(),
    }
}
