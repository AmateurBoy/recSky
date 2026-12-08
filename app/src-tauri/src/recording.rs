//! The one recording the app runs at a time: idle → starting → recording → stopping → idle.
//!
//! While recording, a ticker thread reports levels and times about 20 times a second and saves
//! `metadata.json` every 5 s, like `rec record`. The session itself (capture and writer threads)
//! never waits on the window: a stuck or crashed page cannot stall the recording.

use recsky_recorder::{Metadata, Session, SessionOptions, TrackStatus};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How often levels go to the window.
const TICK: Duration = Duration::from_millis(50);
/// How often `metadata.json` is saved while recording.
const CHECKPOINT_EVERY: Duration = Duration::from_secs(5);
/// How long a quit waits for a recording that is still opening its streams.
const SETTLE_LIMIT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Idle,
    Starting,
    Recording,
    Stopping,
}

/// What the window shows about the recording now.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecStatus {
    pub phase: Phase,
    /// The recording folder, once it exists.
    pub dir: Option<String>,
    pub elapsed_sec: f64,
    pub tracks: Vec<TrackStatus>,
}

impl RecStatus {
    fn idle() -> Self {
        Self {
            phase: Phase::Idle,
            dir: None,
            elapsed_sec: 0.0,
            tracks: Vec::new(),
        }
    }

    fn of(phase: Phase, session: &Session) -> Self {
        Self {
            phase,
            dir: Some(session.dir().display().to_string()),
            elapsed_sec: session.elapsed().as_secs_f64(),
            tracks: session.status(),
        }
    }
}

/// Receives every status change and tick.
pub type Notify = Arc<dyn Fn(&RecStatus) + Send + Sync>;

struct Active {
    session: Arc<Session>,
    stop: Arc<AtomicBool>,
    ticker: JoinHandle<()>,
}

struct Inner {
    phase: Phase,
    active: Option<Active>,
}

pub struct Recorder {
    inner: Mutex<Inner>,
    notify: Notify,
}

/// A finished recording.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stopped {
    pub dir: String,
    pub metadata: Metadata,
}

impl Recorder {
    pub fn new(notify: Notify) -> Self {
        Self {
            inner: Mutex::new(Inner {
                phase: Phase::Idle,
                active: None,
            }),
            notify,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn phase(&self) -> Phase {
        self.lock().phase
    }

    pub fn status(&self) -> RecStatus {
        let inner = self.lock();
        match &inner.active {
            Some(a) => RecStatus::of(inner.phase, &a.session),
            None => RecStatus {
                phase: inner.phase,
                ..RecStatus::idle()
            },
        }
    }

    fn set_phase(&self, phase: Phase) {
        self.lock().phase = phase;
        (self.notify)(&self.status());
    }

    /// Opens every track and starts recording. Blocks while the streams open (up to 10 s each).
    pub fn start(&self, opts: SessionOptions) -> Result<RecStatus, String> {
        {
            let mut inner = self.lock();
            if inner.phase != Phase::Idle {
                return Err(match inner.phase {
                    Phase::Recording => "Already recording".into(),
                    p => format!("Busy: {p:?}").to_lowercase(),
                });
            }
            inner.phase = Phase::Starting;
        }
        (self.notify)(&self.status());

        let session = match Session::start(opts) {
            Ok(s) => Arc::new(s),
            Err(e) => {
                self.set_phase(Phase::Idle);
                return Err(e.to_string());
            }
        };
        let stop = Arc::new(AtomicBool::new(false));
        let ticker = {
            let session = Arc::clone(&session);
            let stop = Arc::clone(&stop);
            let notify = Arc::clone(&self.notify);
            std::thread::Builder::new()
                .name("rec-ticker".into())
                .spawn(move || tick(&session, &stop, &notify))
                .map_err(|e| e.to_string())?
        };
        let status = RecStatus::of(Phase::Recording, &session);
        {
            let mut inner = self.lock();
            inner.phase = Phase::Recording;
            inner.active = Some(Active {
                session,
                stop,
                ticker,
            });
        }
        (self.notify)(&status);
        Ok(status)
    }

    /// Stops the recording and finishes its files. `Ok(None)` if nothing was recording; an error
    /// while it is still starting. Blocks until every file is closed.
    pub fn stop(&self) -> Result<Option<Stopped>, String> {
        let active = {
            let mut inner = self.lock();
            match inner.phase {
                Phase::Idle | Phase::Stopping => return Ok(None),
                Phase::Starting => return Err("The recording is still starting".into()),
                Phase::Recording => {}
            }
            inner.phase = Phase::Stopping;
            inner.active.take()
        };
        let Some(active) = active else {
            self.set_phase(Phase::Idle);
            return Ok(None);
        };
        (self.notify)(&RecStatus::of(Phase::Stopping, &active.session));

        active.stop.store(true, Ordering::SeqCst);
        let _ = active.ticker.join();
        let result = match Arc::try_unwrap(active.session) {
            Ok(session) => {
                let dir = session.dir().display().to_string();
                session
                    .stop()
                    .map(|metadata| Some(Stopped { dir, metadata }))
                    .map_err(|e| e.to_string())
            }
            // Only the ticker shares the session and it has ended; dropping leaves the folder for
            // recovery, as a crash would.
            Err(_) => Err("internal: the session is still shared".into()),
        };
        self.set_phase(Phase::Idle);
        result
    }

    /// For quitting: waits out a start in progress, then stops. Never fails; errors are printed.
    pub fn stop_when_settled(&self) -> Option<Stopped> {
        let deadline = Instant::now() + SETTLE_LIMIT;
        while matches!(self.phase(), Phase::Starting | Phase::Stopping) && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(50));
        }
        match self.stop() {
            Ok(s) => s,
            Err(e) => {
                eprintln!("recsky: stopping the recording failed: {e}");
                None
            }
        }
    }
}

fn tick(session: &Session, stop: &AtomicBool, notify: &Notify) {
    let mut last_checkpoint = Instant::now();
    while !stop.load(Ordering::SeqCst) {
        std::thread::sleep(TICK);
        if stop.load(Ordering::SeqCst) {
            break;
        }
        notify(&RecStatus::of(Phase::Recording, session));
        if last_checkpoint.elapsed() >= CHECKPOINT_EVERY {
            if let Err(e) = session.checkpoint() {
                eprintln!("recsky: saving metadata.json failed: {e}");
            }
            last_checkpoint = Instant::now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn counting() -> (Notify, Arc<AtomicUsize>) {
        let n = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&n);
        (
            Arc::new(move |_: &RecStatus| {
                c.fetch_add(1, Ordering::SeqCst);
            }),
            n,
        )
    }

    #[test]
    fn idle_recorder_stops_to_nothing() {
        let (notify, _) = counting();
        let r = Recorder::new(notify);
        assert_eq!(r.phase(), Phase::Idle);
        assert!(r.stop().unwrap().is_none());
        assert!(r.stop_when_settled().is_none());
        assert_eq!(r.status().phase, Phase::Idle);
    }

    #[test]
    fn a_failed_start_returns_to_idle() {
        let (notify, calls) = counting();
        let r = Recorder::new(notify);
        let d = tempfile::tempdir().unwrap();
        // No tracks: the session refuses before touching the sound server.
        let err = r
            .start(SessionOptions::new(d.path(), Vec::new()))
            .unwrap_err();
        assert!(err.contains("nothing to record"), "{err}");
        assert_eq!(r.phase(), Phase::Idle);
        assert_eq!(calls.load(Ordering::SeqCst), 2, "starting, then idle");
    }

    #[test]
    fn silence_serializes_as_null() {
        let s = RecStatus {
            phase: Phase::Recording,
            dir: Some("/r".into()),
            elapsed_sec: 1.5,
            tracks: vec![TrackStatus {
                kind: recsky_recorder::TrackKind::Microphone,
                file: "microphone.wav".into(),
                device: "mic".into(),
                frames: 72_000,
                rate: 48_000,
                peak_dbfs: f32::NEG_INFINITY,
                rms_dbfs: -40.0,
                clipped_chunks: 0,
                ended: None,
                error: None,
            }],
        };
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["phase"], "recording");
        assert_eq!(v["elapsedSec"], 1.5);
        assert!(v["tracks"][0]["peakDbfs"].is_null());
        assert_eq!(v["tracks"][0]["rmsDbfs"], -40.0);
        assert_eq!(v["tracks"][0]["kind"], "microphone");
    }
}
