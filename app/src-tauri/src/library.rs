//! The recordings on disk, as the window lists them. The folders and their `metadata.json` are the
//! source of truth; nothing here is cached.

use recsky_recorder::{metadata, try_lock, Metadata, RecoverOutcome, Status, TrackKind};
use recsky_transcribe::job::{LOCK_FILE as TRANSCRIBING_LOCK, PARTIAL_FILE};
use recsky_transcribe::transcript::TRANSCRIPT_TXT;
use recsky_transcribe::{TrStatus, TranscriptionMeta};
use serde::Serialize;
use std::fs::{self, File};
use std::path::{Component, Path, PathBuf};

/// The key in `metadata.json` that says when the audio was deleted and the text kept.
const AUDIO_DELETED_KEY: &str = "audioDeletedAt";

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
    /// The tracks' files only; 0 once the audio is deleted.
    pub audio_bytes: u64,
    /// When the audio was deleted (RFC 3339).
    pub audio_deleted_at: Option<String>,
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
            audio_bytes: audio_files(dir, &m).iter().map(|(_, size)| size).sum(),
            audio_deleted_at: m
                .extra
                .get(AUDIO_DELETED_KEY)
                .and_then(|v| v.as_str())
                .map(String::from),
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
            audio_bytes: 0,
            audio_deleted_at: None,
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

/// The tracks' files that are there, with their sizes. A name that is not a plain file name (an
/// edited `metadata.json`) is left out: nothing outside the recording is ever touched.
fn audio_files(dir: &Path, meta: &Metadata) -> Vec<(PathBuf, u64)> {
    meta.tracks
        .iter()
        .filter(|t| {
            let mut parts = Path::new(&t.file).components();
            matches!(parts.next(), Some(Component::Normal(_))) && parts.next().is_none()
        })
        .filter_map(|t| {
            let path = dir.join(&t.file);
            let m = fs::metadata(&path).ok().filter(|m| m.is_file())?;
            Some((path, m.len()))
        })
        .collect()
}

/// Both locks of a recording: while they are held nobody records, repairs or transcribes it.
struct Locks {
    dir: PathBuf,
    _files: [File; 2],
}

const LOCKS: [&str; 2] = [recsky_recorder::LOCK_FILE, TRANSCRIBING_LOCK];

impl Locks {
    fn take(dir: &Path) -> Result<Self, String> {
        let one = |name: &str, busy: &str| {
            try_lock(&dir.join(name))
                .map_err(|e| format!("{name}: {e}"))?
                .ok_or_else(|| busy.to_string())
        };
        let recording = one(LOCKS[0], "запись ещё идёт")?;
        let transcribing = one(LOCKS[1], "идёт расшифровка, сначала отмените её")
            .inspect_err(|_| drop(fs::remove_file(dir.join(LOCKS[0]))))?;
        Ok(Self {
            dir: dir.to_path_buf(),
            _files: [recording, transcribing],
        })
    }
}

impl Drop for Locks {
    // Still locked here: the files close after this.
    fn drop(&mut self) {
        for name in LOCKS {
            let _ = fs::remove_file(self.dir.join(name));
        }
    }
}

/// Deletes the audio of a transcribed recording for good and keeps the text and `metadata.json`.
/// Returns the bytes freed. Refused while the recording is in use or has no text.
pub fn delete_audio(dir: &Path) -> Result<u64, String> {
    let _locks = Locks::take(dir)?;
    let mut meta = metadata::read(dir).map_err(|e| format!("metadata.json: {e}"))?;
    if meta.status == Status::Recording {
        return Err("запись не завершена".into());
    }
    let pending = recsky_transcribe::read_state(&meta)
        .is_some_and(|s| matches!(s.status, TrStatus::Queued | TrStatus::Running));
    if pending {
        return Err("расшифровка не закончена".into());
    }
    let has_text = fs::read_to_string(dir.join(TRANSCRIPT_TXT)).is_ok_and(|t| !t.trim().is_empty());
    if !has_text {
        return Err("нет текста: без аудио от записи ничего не останется".into());
    }
    let mut freed = 0;
    for (path, size) in audio_files(dir, &meta) {
        fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        freed += size;
    }
    // Chunks of a cancelled run: without audio it cannot go on.
    let _ = fs::remove_file(dir.join(PARTIAL_FILE));
    if freed > 0 {
        let now = chrono::Local::now().to_rfc3339();
        meta.extra.insert(AUDIO_DELETED_KEY.into(), now.into());
        metadata::write(dir, &meta).map_err(|e| format!("metadata.json: {e}"))?;
    }
    Ok(freed)
}

/// Deletes a recording's whole folder for good, then the day, month and year folders it leaves
/// empty. Works without a text and with an unreadable `metadata.json`.
pub fn delete_recording(root: &Path, dir: &Path) -> Result<(), String> {
    let root = fs::canonicalize(root).map_err(|e| format!("{}: {e}", root.display()))?;
    let dir = fs::canonicalize(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if dir == root || !dir.starts_with(&root) || !dir.join(metadata::METADATA_FILE).is_file() {
        return Err(format!("{} — не папка записи", dir.display()));
    }
    let locks = Locks::take(&dir)?;
    fs::remove_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    drop(locks);
    for parent in dir.ancestors().skip(1).take_while(|p| *p != root) {
        // Fails on a folder that is not empty: the end.
        if fs::remove_dir(parent).is_err() {
            break;
        }
    }
    Ok(())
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

    fn transcribed(root: &Path, id: &str) -> PathBuf {
        let dir = fake_recording(root, id, "completed", 100);
        fs::write(dir.join(TRANSCRIPT_TXT), "[00:00:01] text\n").unwrap();
        fs::write(dir.join("transcript.json"), "{}").unwrap();
        dir
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        v.sort();
        v
    }

    fn edit_meta(dir: &Path, f: impl FnOnce(&mut Metadata)) {
        let mut m = metadata::read(dir).unwrap();
        f(&mut m);
        metadata::write(dir, &m).unwrap();
    }

    #[test]
    fn deleting_audio_keeps_the_text() {
        let d = tempfile::tempdir().unwrap();
        let dir = transcribed(d.path(), "2026/12/08/10-00-00");
        fs::write(dir.join(PARTIAL_FILE), "x").unwrap();
        assert_eq!(list_recent(d.path(), 1)[0].audio_bytes, 100);
        assert_eq!(delete_audio(&dir), Ok(100));
        assert_eq!(
            names(&dir),
            ["metadata.json", "transcript.json", "transcript.txt"]
        );
        let r = &list_recent(d.path(), 1)[0];
        assert_eq!(r.audio_bytes, 0);
        assert!(r.audio_deleted_at.is_some() && r.has_transcript);
        assert_eq!(r.duration_sec, 12.5);
        assert_eq!(delete_audio(&dir), Ok(0), "a second time is harmless");
        assert_eq!(
            list_recent(d.path(), 1)[0].audio_deleted_at,
            r.audio_deleted_at
        );
    }

    #[test]
    fn audio_stays_without_a_text_or_while_in_use() {
        let d = tempfile::tempdir().unwrap();
        let bare = fake_recording(d.path(), "2026/12/08/10-00-00", "completed", 100);
        let blank = fake_recording(d.path(), "2026/12/08/10-10-00", "completed", 100);
        fs::write(blank.join(TRANSCRIPT_TXT), " \n").unwrap();
        let open = transcribed(d.path(), "2026/12/08/10-20-00");
        edit_meta(&open, |m| m.status = Status::Recording);
        let queued = transcribed(d.path(), "2026/12/08/10-30-00");
        edit_meta(&queued, |m| {
            let s = TranscriptionMeta::new(TrStatus::Queued, Default::default());
            m.extra
                .insert("transcription".into(), serde_json::to_value(s).unwrap());
        });
        for dir in [&bare, &blank, &open, &queued] {
            assert!(delete_audio(dir).is_err(), "{}", dir.display());
            assert!(dir.join("system-audio.wav").exists());
            assert!(!LOCKS.iter().any(|l| dir.join(l).exists()));
        }
        for lock in LOCKS {
            let dir = transcribed(d.path(), "2026/12/08/11-00-00");
            let held = try_lock(&dir.join(lock)).unwrap().unwrap();
            assert!(delete_audio(&dir).is_err(), "{lock}");
            assert!(delete_recording(d.path(), &dir).is_err(), "{lock}");
            assert!(dir.join("system-audio.wav").exists());
            assert!(dir.join(lock).exists(), "the holder's lock file stays");
            drop(held);
            fs::remove_file(dir.join(lock)).unwrap();
        }
    }

    #[test]
    fn only_plain_track_names_are_deleted() {
        let d = tempfile::tempdir().unwrap();
        let dir = transcribed(d.path(), "2026/12/08/10-00-00");
        let outside = dir.parent().unwrap().join("x.wav");
        fs::write(&outside, "x").unwrap();
        for name in ["../x.wav", outside.to_str().unwrap(), "..", ""] {
            edit_meta(&dir, |m| m.tracks[0].file = name.into());
            assert_eq!(delete_audio(&dir), Ok(0), "{name}");
        }
        assert!(outside.exists());
    }

    #[test]
    fn deleting_a_recording_leaves_its_neighbours() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("rec");
        let a = fake_recording(&root, "2026/12/08/10-00-00", "completed", 1);
        let b = fake_recording(&root, "2026/12/08/11-00-00", "completed", 1);
        let c = fake_recording(&root, "2026/11/01/09-00-00", "completed", 1);
        fs::write(c.join("metadata.json"), "{").unwrap();
        assert_eq!(delete_recording(&root, &a), Ok(()));
        assert!(!a.exists() && b.exists() && c.exists());
        assert_eq!(delete_recording(&root, &c), Ok(()), "unreadable metadata");
        assert!(!root.join("2026/11").exists(), "empty folders go");
        assert!(b.exists());
        assert_eq!(delete_recording(&root, &b), Ok(()));
        assert!(root.is_dir(), "the root stays");
        assert_eq!(names(&root), Vec::<String>::new());
    }

    #[test]
    fn only_a_recording_folder_can_be_deleted() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("rec");
        let a = fake_recording(&root, "2026/12/08/10-00-00", "completed", 1);
        let other = fake_recording(d.path(), "other", "completed", 1);
        fs::write(root.join("metadata.json"), "{}").unwrap();
        for dir in [&root, &root.join("2026"), &other, &root.join("../other")] {
            assert!(delete_recording(&root, dir).is_err(), "{}", dir.display());
        }
        assert!(a.exists() && other.exists());
    }
}
