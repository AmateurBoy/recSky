//! The recordings on disk, as the window lists them. The folders and their `metadata.json` are the
//! source of truth; nothing here is cached.

use recsky_recorder::{metadata, RecoverOutcome, Status, TrackKind};
use recsky_transcribe::transcript::TRANSCRIPT_TXT;
use recsky_transcribe::TranscriptionMeta;
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordingSummary {
    /// `2026/12/06/12-30-15`, or the folder path when `metadata.json` does not read.
    pub id: String,
    pub dir: String,
    pub title: Option<String>,
    /// `recording`, `completed`, `recovered`, or `null` when `metadata.json` does not read.
    pub status: Option<Status>,
    pub started_at: Option<String>,
    pub duration_sec: f64,
    pub tracks: Vec<TrackSummary>,
    /// All files in the folder.
    pub size_bytes: u64,
    /// `transcription` from `metadata.json`: queued, running, done, failed or cancelled.
    pub transcription: Option<TranscriptionMeta>,
    /// `transcript.txt` is there (from this or an earlier run).
    pub has_transcript: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackSummary {
    pub kind: TrackKind,
    pub file: String,
    pub duration_sec: f64,
    pub error: Option<String>,
}

/// The newest `limit` recordings under `root`.
pub fn list_recent(root: &Path, limit: usize) -> Vec<RecordingSummary> {
    metadata::dirs(root)
        .into_iter()
        .take(limit)
        .map(|dir| summarize(root, &dir))
        .collect()
}

fn summarize(root: &Path, dir: &Path) -> RecordingSummary {
    let size_bytes = folder_size(dir);
    let has_transcript = dir.join(TRANSCRIPT_TXT).is_file();
    match metadata::read(dir) {
        Ok(m) => RecordingSummary {
            transcription: recsky_transcribe::read_state(&m),
            has_transcript,
            id: m.id,
            dir: dir.display().to_string(),
            title: m.title,
            status: Some(m.status),
            started_at: Some(m.started_at),
            duration_sec: m.duration_sec,
            tracks: m
                .tracks
                .into_iter()
                .map(|t| TrackSummary {
                    kind: t.kind,
                    file: t.file,
                    duration_sec: t.duration_sec,
                    error: t.error,
                })
                .collect(),
            size_bytes,
            error: None,
        },
        Err(e) => RecordingSummary {
            id: dir.strip_prefix(root).unwrap_or(dir).display().to_string(),
            dir: dir.display().to_string(),
            title: None,
            status: None,
            started_at: None,
            duration_sec: 0.0,
            tracks: Vec::new(),
            size_bytes,
            transcription: None,
            has_transcript,
            error: Some(format!("metadata.json: {e}")),
        },
    }
}

fn folder_size(dir: &Path) -> u64 {
    fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|e| e.metadata().ok())
                .filter(|m| m.is_file())
                .map(|m| m.len())
                .sum()
        })
        .unwrap_or(0)
}

/// What startup recovery did with one folder, for the window's banner.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Recovered {
    pub dir: String,
    pub ok: bool,
    pub duration_sec: f64,
    pub error: Option<String>,
}

/// Repairs recordings a crash left unfinished. Folders still locked by a live recorder are skipped.
pub fn recover(root: &Path) -> Vec<Recovered> {
    recsky_recorder::recover(root)
        .into_iter()
        .filter_map(|o| match o {
            RecoverOutcome::Recovered { dir, meta } => Some(Recovered {
                dir: dir.display().to_string(),
                ok: true,
                duration_sec: meta.duration_sec,
                error: None,
            }),
            RecoverOutcome::Failed { dir, error } => Some(Recovered {
                dir: dir.display().to_string(),
                ok: false,
                duration_sec: 0.0,
                error: Some(error),
            }),
            RecoverOutcome::InProgress { .. } => None,
        })
        .collect()
}

/// The recordings repaired by a recovery pass, for the transcription queue.
pub fn recovered_dirs(outcome: &[Recovered]) -> Vec<PathBuf> {
    outcome
        .iter()
        .filter(|r| r.ok)
        .map(|r| PathBuf::from(&r.dir))
        .collect()
}

/// `path` if it is `root` or a folder inside it (after resolving `..` and links); the window may
/// only open those.
pub fn inside_root(root: &Path, path: &Path) -> Option<PathBuf> {
    let root = fs::canonicalize(root).ok()?;
    let path = fs::canonicalize(path).ok()?;
    (path.starts_with(&root) && path.is_dir()).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fake_recording(root: &Path, id: &str, status: &str, wav_bytes: usize) -> PathBuf {
        let dir = root.join(id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("system-audio.wav"), vec![0u8; wav_bytes]).unwrap();
        let meta = json!({
            "version": 1, "id": id, "title": null, "status": status,
            "startedAt": "2026-12-08T10:00:00+02:00", "endedAt": null, "durationSec": 12.5,
            "tracks": [{
                "kind": "system", "file": "system-audio.wav", "source": {"kind": "systemMonitor", "sink": null},
                "device": "x.monitor", "rate": 48000, "channels": 2, "frames": 600000, "durationSec": 12.5,
                "firstSampleSec": 0.1, "paddedFrames": 0, "clippedChunks": 0, "error": null
            }],
            "events": [], "app": {"name": "recSky", "version": "0.1.0"}
        });
        fs::write(dir.join("metadata.json"), meta.to_string()).unwrap();
        dir
    }

    #[test]
    fn newest_first_with_sizes_and_limit() {
        let d = tempfile::tempdir().unwrap();
        fake_recording(d.path(), "2026/12/07/09-00-00", "completed", 100);
        fake_recording(d.path(), "2026/12/08/10-00-00", "recovered", 200);
        fake_recording(d.path(), "2026/12/08/11-00-00", "completed", 300);
        let all = list_recent(d.path(), 10);
        let ids: Vec<_> = all.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "2026/12/08/11-00-00",
                "2026/12/08/10-00-00",
                "2026/12/07/09-00-00"
            ]
        );
        assert_eq!(all[1].status, Some(Status::Recovered));
        assert_eq!(all[0].tracks[0].kind, TrackKind::System);
        assert!(
            all[0].size_bytes > 300,
            "the WAV and metadata.json both count"
        );
        assert_eq!(list_recent(d.path(), 2).len(), 2);
    }

    #[test]
    fn unreadable_metadata_is_listed_with_an_error() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("2026/12/08/12-00-00");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("metadata.json"), b"{").unwrap();
        let all = list_recent(d.path(), 10);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].id, "2026/12/08/12-00-00");
        assert!(all[0].status.is_none());
        assert!(all[0].error.is_some());
    }

    #[test]
    fn only_folders_inside_the_root_open() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("rec");
        let inner = fake_recording(&root, "2026/12/08/10-00-00", "completed", 1);
        assert!(inside_root(&root, &inner).is_some());
        assert!(inside_root(&root, &root).is_some());
        assert!(inside_root(&root, &root.join("2026/../..")).is_none());
        assert!(inside_root(&root, d.path()).is_none());
        assert!(
            inside_root(&root, &inner.join("system-audio.wav")).is_none(),
            "folders only"
        );
        assert!(inside_root(&root, &root.join("missing")).is_none());
    }
}
