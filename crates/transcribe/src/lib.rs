//! Transcription of recSky recordings with whisper.cpp, outside the recording process.
//!
//! The app (and `rec transcribe`) runs [`job::run`] for a recording folder, through the
//! [`queue::Queue`] in the app. The job starts `recsky-transcriber`, a separate binary that links
//! whisper.cpp: if ggml aborts on a GPU error, only that process dies, and the job goes on from
//! its last chunk on the CPU. The pieces that do not need whisper live here and are tested
//! without a model:
//!
//! - [`protocol`]: the JSON the job and the transcriber exchange;
//! - [`audio`]: 48 kHz stereo or mono tracks into 16 kHz mono;
//! - [`chunks`]: speech into chunks of at most 30 s at pauses, tracks into bounded windows;
//! - [`transcript`]: sentences, speakers, `transcript.json` and `transcript.txt`;
//! - [`models`]: the model catalog and verified, resumable downloads.
//!
//! ```text
//! <recording>/transcript.json   transcript.txt          the result
//!             .transcript.partial.jsonl                  finished chunks of a run in progress
//!             .transcriber.log  .transcribing.lock
//! ```

pub mod audio;
pub mod chunks;
pub mod job;
pub mod models;
pub mod protocol;
pub mod queue;
pub mod transcript;

pub use job::{
    find_transcriber, read_state, JobError, Options, Outcome, Progress, Stage, TrStatus,
    TranscriptionMeta,
};
pub use protocol::{Device, Language};
pub use queue::{Finished, Queue, QueueEvent, QueueStatus};
