//! Recording sessions: several capture tracks written side by side into one folder,
//! durable while recording and repairable after a crash.
//!
//! ```text
//! <root>/2026/12/06/12-30-15/
//!   system-audio.wav   microphone.wav   metadata.json   .recording.lock (while recording)
//! ```

pub mod metadata;
mod session;
pub mod wav;

pub use metadata::{EventMeta, Metadata, Status, TrackKind, TrackMeta};
pub use session::{
    recover, try_lock, RecoverOutcome, Session, SessionOptions, TrackPlan, TrackStatus, LOCK_FILE,
};

use std::path::PathBuf;

/// The recordings root when nothing else is chosen: `$RECSKY_ROOT`, else `~/Recordings`.
/// `None` only if neither that variable nor `HOME` is set.
pub fn default_root() -> Option<PathBuf> {
    if let Some(r) = std::env::var_os("RECSKY_ROOT").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(r));
    }
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(|h| PathBuf::from(h).join("Recordings"))
}

#[derive(Debug, thiserror::Error)]
pub enum RecorderError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Capture(#[from] recsky_capture::CaptureError),
    #[error("{0}")]
    Other(String),
}
