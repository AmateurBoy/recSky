//! The transcription queue of the app: one job at a time, in a thread of its own.
//!
//! A queued recording is marked `queued` in its `metadata.json`, so the queue outlives the app:
//! [`Queue::resume`] puts back whatever was queued or running when the app went away, and the job
//! itself goes on from its last finished chunk.

use crate::job::{self, JobError, Options, Outcome, Progress, TrStatus, TranscriptionMeta};
use recsky_recorder::metadata;
use serde::Serialize;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How often progress reaches the window at most.
const PROGRESS_EVERY: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueStatus {
    pub current: Option<CurrentJob>,
    /// Recording folders waiting, in order.
    pub waiting: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CurrentJob {
    pub dir: String,
    pub progress: Option<Progress>,
}

/// A job ended.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Finished {
    pub dir: String,
    pub ok: bool,
    pub cancelled: bool,
    pub error: Option<String>,
    pub outcome: Option<Outcome>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum QueueEvent {
    Status(QueueStatus),
    Finished(Finished),
}

/// The options for the next job (the settings may change between jobs), or why there are none.
pub type OptionsFn = dyn Fn() -> Result<Options, String> + Send + Sync;
pub type NotifyFn = dyn Fn(QueueEvent) + Send + Sync;

struct Entry {
    dir: PathBuf,
    fresh: bool,
}

struct Current {
    dir: PathBuf,
    cancel: Arc<AtomicBool>,
    progress: Option<Progress>,
}

#[derive(Default)]
struct State {
    waiting: VecDeque<Entry>,
    current: Option<Current>,
}

pub struct Queue {
    state: Mutex<State>,
    wake: Condvar,
    options: Box<OptionsFn>,
    notify: Box<NotifyFn>,
}

impl Queue {
    /// Starts the worker thread.
    pub fn start(
        options: impl Fn() -> Result<Options, String> + Send + Sync + 'static,
        notify: impl Fn(QueueEvent) + Send + Sync + 'static,
    ) -> Arc<Self> {
        let q = Arc::new(Self {
            state: Mutex::new(State::default()),
            wake: Condvar::new(),
            options: Box::new(options),
            notify: Box::new(notify),
        });
        let worker = Arc::clone(&q);
        std::thread::Builder::new()
            .name("transcription".into())
            .spawn(move || worker.work())
            .expect("spawn the transcription thread");
        q
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Queues a recording; `fresh` drops what an unfinished earlier run left. `false` if it is
    /// already queued or running. A recording whose audio was deleted is refused: its job could only
    /// fail, and the `queued` mark would bring it back at every start.
    pub fn enqueue(&self, dir: &Path, fresh: bool) -> Result<bool, String> {
        {
            let mut st = self.lock();
            let busy = st.current.as_ref().is_some_and(|c| c.dir == dir)
                || st.waiting.iter().any(|e| e.dir == dir);
            if busy {
                return Ok(false);
            }
            let meta = metadata::read(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            if !meta.tracks.iter().any(|t| dir.join(&t.file).is_file()) {
                return Err(format!("{}: {}", dir.display(), JobError::NoAudio));
            }
            job::update_state(dir, |old| {
                let language = old.as_ref().map(|o| o.language).unwrap_or_default();
                let mut s =
                    old.unwrap_or_else(|| TranscriptionMeta::new(TrStatus::Queued, language));
                s.status = TrStatus::Queued;
                s.error = None;
                s
            })
            .map_err(|e| format!("{}: {e}", dir.display()))?;
            st.waiting.push_back(Entry {
                dir: dir.to_path_buf(),
                fresh,
            });
        }
        self.wake.notify_one();
        self.send_status();
        Ok(true)
    }

    /// Takes a recording out of the queue, or stops it if it is running. `false` if it is neither.
    pub fn cancel(&self, dir: &Path) -> bool {
        let mut st = self.lock();
        if let Some(c) = st.current.as_ref().filter(|c| c.dir == dir) {
            c.cancel.store(true, Ordering::SeqCst);
            return true;
        }
        let before = st.waiting.len();
        st.waiting.retain(|e| e.dir != dir);
        let removed = st.waiting.len() != before;
        drop(st);
        if removed {
            let _ = job::update_state(dir, |old| {
                let mut s = old.unwrap_or_else(|| {
                    TranscriptionMeta::new(TrStatus::Cancelled, Default::default())
                });
                s.status = TrStatus::Cancelled;
                s
            });
            self.send_status();
        }
        removed
    }

    pub fn status(&self) -> QueueStatus {
        let st = self.lock();
        QueueStatus {
            current: st.current.as_ref().map(|c| CurrentJob {
                dir: c.dir.display().to_string(),
                progress: c.progress.clone(),
            }),
            waiting: st
                .waiting
                .iter()
                .map(|e| e.dir.display().to_string())
                .collect(),
        }
    }

    /// Queues again, oldest first, the recordings under `root` that were queued or running.
    pub fn resume(&self, root: &Path) -> usize {
        let mut n = 0;
        for dir in metadata::dirs(root).into_iter().rev() {
            let Ok(meta) = metadata::read(&dir) else {
                continue;
            };
            let pending = job::read_state(&meta)
                .is_some_and(|s| matches!(s.status, TrStatus::Queued | TrStatus::Running));
            if pending && self.enqueue(&dir, false) == Ok(true) {
                n += 1;
            }
        }
        n
    }

    fn send_status(&self) {
        (self.notify)(QueueEvent::Status(self.status()));
    }

    fn work(&self) {
        loop {
            let (entry, cancel) = {
                let mut st = self.lock();
                let entry = loop {
                    if let Some(e) = st.waiting.pop_front() {
                        break e;
                    }
                    st = self.wake.wait(st).unwrap_or_else(|e| e.into_inner());
                };
                let cancel = Arc::new(AtomicBool::new(false));
                st.current = Some(Current {
                    dir: entry.dir.clone(),
                    cancel: Arc::clone(&cancel),
                    progress: None,
                });
                (entry, cancel)
            };
            self.send_status();
            let result = match (self.options)() {
                Ok(mut opts) => {
                    opts.fresh = entry.fresh;
                    let mut last = Instant::now() - PROGRESS_EVERY;
                    let mut last_stage = None;
                    let mut on = |p: &Progress| {
                        if let Some(c) = self.lock().current.as_mut() {
                            c.progress = Some(p.clone());
                        }
                        if last.elapsed() >= PROGRESS_EVERY || last_stage != Some(p.stage) {
                            last = Instant::now();
                            last_stage = Some(p.stage);
                            self.send_status();
                        }
                    };
                    job::run(&entry.dir, &opts, &mut on, &cancel)
                }
                Err(why) => {
                    let _ = job::update_state(&entry.dir, |old| {
                        let mut s = old.unwrap_or_else(|| {
                            TranscriptionMeta::new(TrStatus::Failed, Default::default())
                        });
                        s.status = TrStatus::Failed;
                        s.error = Some(why.clone());
                        s
                    });
                    Err(JobError::Failed(why))
                }
            };
            self.lock().current = None;
            let finished = Finished {
                dir: entry.dir.display().to_string(),
                ok: result.is_ok(),
                cancelled: matches!(result, Err(JobError::Cancelled)),
                error: result.as_ref().err().map(|e| e.to_string()),
                outcome: result.ok(),
            };
            (self.notify)(QueueEvent::Finished(finished));
            self.send_status();
        }
    }
}
