//! What the app and `recsky-transcriber` say to each other.
//!
//! The app starts `recsky-transcriber run`, writes one [`Job`] as JSON to its stdin and closes it.
//! The transcriber answers with one [`Event`] per line on stdout and logs to stderr. A crash
//! (ggml aborts when GPU memory runs out) ends the output without [`Event::Done`]; every
//! [`Event::Chunk`] before it is final, so the app resumes from the last one.
//!
//! `recsky-transcriber probe` prints one [`Probe`] instead.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The language the user asked for. `Auto` picks Russian or English for every chunk separately:
/// recordings switch between them, and whisper translates a whole file into the language of its
/// first 30 seconds otherwise.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    Auto,
    Ru,
    En,
}

impl Language {
    /// The whisper code of a fixed language.
    pub fn code(self) -> Option<&'static str> {
        match self {
            Language::Auto => None,
            Language::Ru => Some("ru"),
            Language::En => Some("en"),
        }
    }
}

/// Where the user wants transcription to run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Device {
    /// The discrete GPU if there is one, else the CPU.
    #[default]
    Auto,
    Gpu,
    Cpu,
}

/// One run of the transcriber.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub model: PathBuf,
    pub vad_model: PathBuf,
    pub language: Language,
    /// Run on the GPU (`gpu_device`), else on the CPU.
    pub gpu: bool,
    /// whisper.cpp's `gpu_device`: the index among GPUs in ggml's order. `None` takes the first
    /// discrete one; integrated GPUs are slower than the CPU here.
    pub gpu_device: Option<i32>,
    /// CPU threads; `None` is the number of cores, at most 8.
    pub threads: Option<i32>,
    pub tracks: Vec<JobTrack>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobTrack {
    /// The track's file name, echoed in events.
    pub file: String,
    pub path: PathBuf,
    /// Skip the audio before this point (a resumed job).
    pub start_sec: f64,
}

/// A piece of text with its time in the track, in seconds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "event",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Event {
    /// The model is loaded.
    Ready {
        /// `vulkan` or `cpu`.
        backend: String,
        /// The GPU's name, or `cpu`.
        device: String,
        model: String,
        whisper: String,
        load_sec: f64,
    },
    /// A track starts.
    Track {
        file: String,
        duration_sec: f64,
    },
    /// One chunk of speech, final.
    Chunk {
        file: String,
        start: f64,
        end: f64,
        /// The language it was transcribed in.
        lang: String,
        /// The Russian and English probabilities when the language was detected.
        p_ru: Option<f32>,
        p_en: Option<f32>,
        segments: Vec<Segment>,
    },
    /// Everything before `sec` is done (it may hold no speech).
    Progress {
        file: String,
        sec: f64,
    },
    TrackDone {
        file: String,
    },
    Done,
    /// The run failed; the process exits with an error after this.
    Error {
        message: String,
    },
}

/// What `recsky-transcriber probe` finds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Probe {
    /// The whisper.cpp version.
    pub whisper: String,
    /// Whether this build has a GPU backend (Vulkan).
    pub gpu_build: bool,
    /// GPUs in whisper.cpp's `gpu_device` order.
    pub gpus: Vec<Gpu>,
    /// The `gpu_device` [`Device::Auto`] uses: the first discrete GPU.
    pub preferred_gpu: Option<i32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Gpu {
    pub index: i32,
    pub name: String,
    pub integrated: bool,
    pub free_mib: u64,
    pub total_mib: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_are_one_json_object_per_line() {
        let e = Event::Chunk {
            file: "microphone.wav".into(),
            start: 1.5,
            end: 9.0,
            lang: "ru".into(),
            p_ru: Some(0.9),
            p_en: Some(0.05),
            segments: vec![Segment {
                start: 1.5,
                end: 4.0,
                text: " Привет.".into(),
            }],
        };
        let line = serde_json::to_string(&e).unwrap();
        assert!(!line.contains('\n'));
        assert!(line.starts_with(r#"{"event":"chunk","file":"microphone.wav""#));
        assert!(line.contains(r#""pRu":0.9"#));
        assert_eq!(serde_json::from_str::<Event>(&line).unwrap(), e);
        let done: Event = serde_json::from_str(r#"{"event":"trackDone","file":"a.wav"}"#).unwrap();
        assert_eq!(
            done,
            Event::TrackDone {
                file: "a.wav".into()
            }
        );
        assert_eq!(
            serde_json::to_string(&Event::Done).unwrap(),
            r#"{"event":"done"}"#
        );
    }

    #[test]
    fn job_round_trips() {
        let job = Job {
            model: "/m/ggml-small.bin".into(),
            vad_model: "/m/ggml-silero-v5.1.2.bin".into(),
            language: Language::Auto,
            gpu: true,
            gpu_device: None,
            threads: Some(4),
            tracks: vec![JobTrack {
                file: "system-audio.wav".into(),
                path: "/r/system-audio.wav".into(),
                start_sec: 12.5,
            }],
        };
        let json = serde_json::to_string(&job).unwrap();
        assert!(json.contains(r#""vadModel""#) && json.contains(r#""language":"auto""#));
        assert_eq!(serde_json::from_str::<Job>(&json).unwrap(), job);
    }
}
