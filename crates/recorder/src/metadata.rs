//! `metadata.json`: the description of one recording folder. Files are the source of truth;
//! any index (SQLite, the UI) is rebuilt from them.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub const METADATA_FILE: &str = "metadata.json";
pub const FORMAT_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// Being recorded now, or the recorder died (see [`crate::recover`]).
    Recording,
    Completed,
    /// The recorder died and the files were repaired afterwards.
    Recovered,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrackKind {
    System,
    Microphone,
    App,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Metadata {
    pub version: u32,
    /// The folder relative to the recordings root, e.g. `2026/12/06/12-30-15`.
    pub id: String,
    pub title: Option<String>,
    pub status: Status,
    /// RFC 3339 with the local offset.
    pub started_at: String,
    pub ended_at: Option<String>,
    pub duration_sec: f64,
    pub tracks: Vec<TrackMeta>,
    pub events: Vec<EventMeta>,
    pub app: AppMeta,
    /// Fields written by later versions or other modules (transcription), kept on rewrite.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackMeta {
    pub kind: TrackKind,
    pub file: String,
    /// What was asked for (`recsky_capture::Source` as JSON).
    pub source: Value,
    /// The device it recorded from at the start; moves are in `events`.
    pub device: String,
    pub rate: u32,
    pub channels: u16,
    pub frames: u64,
    pub duration_sec: f64,
    /// When the first sample of this track was captured, in seconds after the session start.
    /// Tracks start a few milliseconds apart; this aligns them.
    pub first_sample_sec: Option<f64>,
    /// Silence inserted for audio the server could not deliver (reconnects, holes, paused apps).
    pub padded_frames: u64,
    pub clipped_chunks: u64,
    pub error: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventMeta {
    /// Seconds after the session start.
    pub at_sec: f64,
    /// The track's file, or empty for the whole session.
    pub track: String,
    pub kind: String,
    pub detail: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AppMeta {
    pub name: String,
    pub version: String,
}

impl AppMeta {
    pub fn current() -> Self {
        Self {
            name: "recSky".into(),
            version: env!("CARGO_PKG_VERSION").into(),
        }
    }
}

/// Writes `metadata.json` atomically: a temporary file, fsync, rename, fsync of the folder.
pub fn write(dir: &Path, meta: &Metadata) -> io::Result<()> {
    let tmp = dir.join(".metadata.json.tmp");
    let mut f = File::create(&tmp)?;
    let json = serde_json::to_vec_pretty(meta).map_err(io::Error::other)?;
    f.write_all(&json)?;
    f.write_all(b"\n")?;
    f.sync_all()?;
    fs::rename(&tmp, dir.join(METADATA_FILE))?;
    crate::wav::sync_dir(dir)
}

pub fn read(dir: &Path) -> io::Result<Metadata> {
    let bytes = fs::read(dir.join(METADATA_FILE))?;
    serde_json::from_slice(&bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Every recording folder under `root` (`YYYY/MM/DD/HH-MM-SS`), newest first.
pub fn list(root: &Path) -> Vec<(PathBuf, io::Result<Metadata>)> {
    dirs(root)
        .into_iter()
        .map(|d| {
            let m = read(&d);
            (d, m)
        })
        .collect()
}

/// The recording folders under `root`, newest first, without reading their metadata.
pub fn dirs(root: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    collect(root, 0, &mut dirs);
    dirs.sort();
    dirs.reverse();
    dirs
}

fn collect(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if dir.join(METADATA_FILE).is_file() {
        out.push(dir.to_path_buf());
        return;
    }
    if depth >= 4 {
        return;
    }
    if let Ok(entries) = fs::read_dir(dir) {
        for e in entries.flatten() {
            if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                collect(&e.path(), depth + 1, out);
            }
        }
    }
}
