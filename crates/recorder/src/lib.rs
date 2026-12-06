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
pub use session::{recover, RecoverOutcome, Session, SessionOptions, TrackPlan, TrackStatus};

#[derive(Debug, thiserror::Error)]
pub enum RecorderError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Capture(#[from] recsky_capture::CaptureError),
    #[error("{0}")]
    Other(String),
}
