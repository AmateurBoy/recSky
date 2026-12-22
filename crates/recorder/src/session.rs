use crate::metadata::{self, AppMeta, EventMeta, Metadata, Status, TrackKind, TrackMeta};
use crate::wav::{self, WavSpec, WavWriter};
use crate::RecorderError;
use chrono::{DateTime, Local};
use recsky_capture::{Capture, CaptureEvent, Source, Spec};
use serde::Serialize;
use serde_json::Map;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Held (flock) by whoever writes the recording: the recorder, recovery or a deletion.
pub const LOCK_FILE: &str = ".recording.lock";
/// A gap in an application track longer than this is filled with silence (the app paused).
const APP_GAP: Duration = Duration::from_millis(500);

/// One track to record.
#[derive(Clone, Debug)]
pub struct TrackPlan {
    pub kind: TrackKind,
    pub source: Source,
    pub spec: Spec,
    pub file: String,
}

impl TrackPlan {
    /// Everything the computer plays (`sink: None` follows the default output), stereo 48 kHz.
    pub fn system(sink: Option<String>) -> Self {
        Self {
            kind: TrackKind::System,
            source: Source::SystemMonitor { sink },
            spec: Spec::new(48_000, 2),
            file: "system-audio.wav".into(),
        }
    }

    /// A microphone (`None` follows the default input), mono 48 kHz.
    pub fn microphone(source: Option<String>) -> Self {
        Self {
            kind: TrackKind::Microphone,
            source: Source::Input { source },
            spec: Spec::new(48_000, 1),
            file: "microphone.wav".into(),
        }
    }

    /// One application's playback stream, stereo 48 kHz.
    pub fn app(sink_input: u32, name: &str) -> Self {
        let slug: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect::<String>()
            .trim_matches('-')
            .to_string();
        let slug = if slug.is_empty() {
            "app".to_string()
        } else {
            slug
        };
        Self {
            kind: TrackKind::App,
            source: Source::App { sink_input },
            spec: Spec::new(48_000, 2),
            file: format!("app-{slug}-{sink_input}.wav"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct SessionOptions {
    /// The recordings root; the session gets `<root>/YYYY/MM/DD/HH-MM-SS/`.
    pub root: PathBuf,
    pub tracks: Vec<TrackPlan>,
    pub title: Option<String>,
    /// How often WAV headers are rewritten and data is flushed to disk.
    pub sync_every: Duration,
}

impl SessionOptions {
    pub fn new(root: impl Into<PathBuf>, tracks: Vec<TrackPlan>) -> Self {
        Self {
            root: root.into(),
            tracks,
            title: None,
            sync_every: Duration::from_secs(2),
        }
    }
}

/// What a track looks like right now, for level meters and status lines.
/// In JSON a `-inf` level (digital silence) becomes `null`.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackStatus {
    pub kind: TrackKind,
    pub file: String,
    pub device: String,
    pub frames: u64,
    pub rate: u32,
    /// Of the last chunk (≈50 ms); `-inf` for digital silence.
    pub peak_dbfs: f32,
    pub rms_dbfs: f32,
    pub clipped_chunks: u64,
    /// Why the track stopped before the session, if it did.
    pub ended: Option<String>,
    pub error: Option<String>,
}

struct Shared {
    meta: Mutex<Metadata>,
    status: Mutex<Vec<TrackStatus>>,
    started: Instant,
}

impl Shared {
    fn event(&self, track: &str, kind: &str, detail: impl Into<String>) {
        let at_sec = round_ms(self.started.elapsed().as_secs_f64());
        let mut m = self.meta.lock().unwrap();
        m.events.push(EventMeta {
            at_sec,
            track: track.into(),
            kind: kind.into(),
            detail: detail.into(),
        });
    }
}

struct Outcome {
    frames: u64,
    first_sample_sec: Option<f64>,
    padded_frames: u64,
    clipped_chunks: u64,
    error: Option<String>,
}

/// A recording in progress. Call [`Session::stop`] to finish it; dropping it without `stop`
/// leaves the folder as a crash would, for [`recover`] to repair.
pub struct Session {
    dir: PathBuf,
    lock: Option<File>,
    shared: Arc<Shared>,
    captures: Vec<Capture>,
    writers: Vec<JoinHandle<Outcome>>,
}

impl Session {
    pub fn start(opts: SessionOptions) -> Result<Session, RecorderError> {
        if opts.tracks.is_empty() {
            return Err(RecorderError::Other("nothing to record: no tracks".into()));
        }
        let now = Local::now();
        let (dir, id) = new_session_dir(&opts.root, &now)?;
        let lock = match try_lock(&dir.join(LOCK_FILE))? {
            Some(f) => f,
            None => return Err(RecorderError::Other(format!("{} is locked", dir.display()))),
        };
        let started = Instant::now();
        let meta = Metadata {
            version: metadata::FORMAT_VERSION,
            id,
            title: opts.title.clone(),
            status: Status::Recording,
            started_at: now.to_rfc3339(),
            ended_at: None,
            duration_sec: 0.0,
            tracks: opts
                .tracks
                .iter()
                .map(|t| TrackMeta {
                    kind: t.kind,
                    file: t.file.clone(),
                    source: serde_json::to_value(&t.source).unwrap_or_default(),
                    device: String::new(),
                    rate: t.spec.rate,
                    channels: t.spec.channels as u16,
                    frames: 0,
                    duration_sec: 0.0,
                    first_sample_sec: None,
                    padded_frames: 0,
                    clipped_chunks: 0,
                    error: None,
                    extra: Map::new(),
                })
                .collect(),
            events: Vec::new(),
            app: AppMeta::current(),
            extra: Map::new(),
        };
        metadata::write(&dir, &meta)?;

        let shared = Arc::new(Shared {
            meta: Mutex::new(meta),
            status: Mutex::new(Vec::new()),
            started,
        });
        let mut captures = Vec::new();
        let mut channels = Vec::new();
        for t in &opts.tracks {
            match Capture::start(t.source.clone(), t.spec, &t.file) {
                Ok((cap, rx)) => {
                    captures.push(cap);
                    channels.push(rx);
                }
                Err(e) => {
                    drop(captures);
                    let _ = fs::remove_dir_all(&dir);
                    return Err(RecorderError::Other(format!("{}: {e}", t.file)));
                }
            }
        }
        let mut writers_ready = Vec::new();
        for (t, cap) in opts.tracks.iter().zip(&captures) {
            let spec = WavSpec {
                rate: t.spec.rate,
                channels: t.spec.channels as u16,
            };
            match WavWriter::create(&dir.join(&t.file), spec, opts.sync_every) {
                Ok(w) => writers_ready.push(w),
                Err(e) => {
                    drop(captures);
                    let _ = fs::remove_dir_all(&dir);
                    return Err(e.into());
                }
            }
            shared.status.lock().unwrap().push(TrackStatus {
                kind: t.kind,
                file: t.file.clone(),
                device: cap.device().to_string(),
                frames: 0,
                rate: t.spec.rate,
                peak_dbfs: f32::NEG_INFINITY,
                rms_dbfs: f32::NEG_INFINITY,
                clipped_chunks: 0,
                ended: None,
                error: None,
            });
        }
        {
            let mut m = shared.meta.lock().unwrap();
            for (tm, cap) in m.tracks.iter_mut().zip(&captures) {
                tm.device = cap.device().to_string();
            }
            metadata::write(&dir, &m)?;
        }
        let writers = writers_ready
            .into_iter()
            .zip(channels)
            .enumerate()
            .map(|(i, (w, rx))| {
                let shared = Arc::clone(&shared);
                let pad_gaps = opts.tracks[i].kind == TrackKind::App;
                std::thread::Builder::new()
                    .name(format!("writer-{}", opts.tracks[i].file))
                    .spawn(move || write_track(i, w, rx, shared, pad_gaps))
                    .expect("spawn writer thread")
            })
            .collect();
        Ok(Session {
            dir,
            lock: Some(lock),
            shared,
            captures,
            writers,
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn elapsed(&self) -> Duration {
        self.shared.started.elapsed()
    }

    pub fn status(&self) -> Vec<TrackStatus> {
        self.shared.status.lock().unwrap().clone()
    }

    /// Saves the current state to `metadata.json` (frames and events so far).
    pub fn checkpoint(&self) -> io::Result<()> {
        let status = self.status();
        let mut m = self.shared.meta.lock().unwrap();
        for (tm, st) in m.tracks.iter_mut().zip(&status) {
            tm.frames = st.frames;
            tm.duration_sec = round_ms(st.frames as f64 / st.rate as f64);
        }
        m.duration_sec = round_ms(self.shared.started.elapsed().as_secs_f64());
        metadata::write(&self.dir, &m)
    }

    /// Stops every track, finishes the files and marks the recording completed.
    pub fn stop(mut self) -> Result<Metadata, RecorderError> {
        for c in self.captures.drain(..) {
            c.stop();
        }
        let outcomes: Vec<Outcome> = self
            .writers
            .drain(..)
            .map(|h| {
                h.join().unwrap_or(Outcome {
                    frames: 0,
                    first_sample_sec: None,
                    padded_frames: 0,
                    clipped_chunks: 0,
                    error: Some("writer thread panicked".into()),
                })
            })
            .collect();
        let mut m = self.shared.meta.lock().unwrap().clone();
        for (tm, o) in m.tracks.iter_mut().zip(&outcomes) {
            tm.frames = o.frames;
            tm.duration_sec = round_ms(o.frames as f64 / tm.rate as f64);
            tm.first_sample_sec = o.first_sample_sec.map(round_ms);
            tm.padded_frames = o.padded_frames;
            tm.clipped_chunks = o.clipped_chunks;
            tm.error = o.error.clone();
        }
        m.status = Status::Completed;
        m.ended_at = Some(Local::now().to_rfc3339());
        m.duration_sec = m.tracks.iter().map(|t| t.duration_sec).fold(0.0, f64::max);
        metadata::write(&self.dir, &m)?;
        self.lock.take();
        let _ = fs::remove_file(self.dir.join(LOCK_FILE));
        Ok(m)
    }
}

fn write_track(
    index: usize,
    mut w: WavWriter,
    rx: Receiver<CaptureEvent>,
    shared: Arc<Shared>,
    pad_gaps: bool,
) -> Outcome {
    let spec = w.spec();
    let rate = spec.rate as f64;
    let ch = spec.channels as usize;
    let file = shared.status.lock().unwrap()[index].file.clone();
    // Every track starts at the session start: sample n of any track is session time n / rate.
    let origin = shared.started;
    let mut first_at: Option<Instant> = None;
    let mut resync = false;
    let mut padded = 0u64;
    let mut clipped = 0u64;
    let mut error: Option<String> = None;

    // Silence that brings the track up to the session time `now`, before `incoming` frames.
    let catch_up = |w: &mut WavWriter, now: Instant, incoming: u64| -> u64 {
        let expected = (now.saturating_duration_since(origin).as_secs_f64() * rate) as u64;
        expected.saturating_sub(w.frames() + incoming)
    };

    for ev in rx.iter() {
        if error.is_some() {
            continue; // keep draining so the capture thread never blocks
        }
        let res: io::Result<()> = (|| {
            match ev {
                CaptureEvent::Data { samples, at } => {
                    let frames = (samples.len() / ch) as u64;
                    if first_at.is_none() {
                        // A monitor only delivers what its output renders after we connect; the
                        // output may already hold up to its latency (seconds on some players).
                        let chunk = Duration::from_secs_f64(frames as f64 / rate);
                        first_at = Some(at.checked_sub(chunk).unwrap_or(at).max(origin));
                        let lead = catch_up(&mut w, at, frames);
                        if lead > 0 {
                            w.write_silence(lead)?;
                            padded += lead;
                            if lead as f64 > 0.1 * rate {
                                shared.event(
                                    &file,
                                    "late-start",
                                    format!(
                                        "first audio {:.2} s after the start; the gap is silence",
                                        lead as f64 / rate
                                    ),
                                );
                            }
                        }
                    } else if resync {
                        // After a reconnect or a move the new stream starts late too.
                        let gap = catch_up(&mut w, at, frames);
                        if gap > 0 {
                            w.write_silence(gap)?;
                            padded += gap;
                        }
                        if gap as f64 > 0.1 * rate {
                            shared.event(
                                &file,
                                "gap",
                                format!(
                                    "{:.2} s of silence: no audio while switching devices",
                                    gap as f64 / rate
                                ),
                            );
                        }
                    } else if pad_gaps {
                        let gap = catch_up(&mut w, at, frames);
                        if gap as f64 > APP_GAP.as_secs_f64() * rate {
                            w.write_silence(gap)?;
                            padded += gap;
                            shared.event(
                                &file,
                                "gap",
                                format!("{:.2} s of silence: the stream paused", gap as f64 / rate),
                            );
                        }
                    }
                    resync = false;
                    w.write_samples(&samples)?;
                    let (peak, sum_sq) = samples.iter().fold((0i32, 0f64), |(p, s), &x| {
                        (p.max((x as i32).abs()), s + (x as f64) * (x as f64))
                    });
                    if peak >= i16::MAX as i32 {
                        clipped += 1;
                    }
                    let rms = (sum_sq / samples.len().max(1) as f64).sqrt();
                    let mut st = shared.status.lock().unwrap();
                    let s = &mut st[index];
                    s.frames = w.frames();
                    s.peak_dbfs = dbfs(peak as f64);
                    s.rms_dbfs = dbfs(rms);
                    s.clipped_chunks = clipped;
                }
                CaptureEvent::Hole { bytes } => {
                    let frames = bytes as u64 / (ch as u64 * 2);
                    w.write_silence(frames)?;
                    padded += frames;
                    shared.event(
                        &file,
                        "hole",
                        format!("{frames} frames missing, filled with silence"),
                    );
                }
                CaptureEvent::Overflow => {
                    shared.event(
                        &file,
                        "overflow",
                        "the server dropped audio that was not read in time",
                    );
                }
                CaptureEvent::Moved { device, reason } => {
                    resync = true;
                    shared.event(&file, "moved", format!("now recording {device}: {reason}"));
                    shared.status.lock().unwrap()[index].device = device;
                }
                CaptureEvent::Reconnected {
                    device,
                    lost_at,
                    reason,
                } => {
                    resync = true;
                    let lost = lost_at.elapsed().as_secs_f64();
                    shared.event(
                        &file,
                        "reconnected",
                        format!("{reason}; back after {lost:.2} s on {device}"),
                    );
                    shared.status.lock().unwrap()[index].device = device;
                }
                CaptureEvent::Ended { reason } => {
                    shared.event(&file, "ended", reason.clone());
                    shared.status.lock().unwrap()[index].ended = Some(reason);
                }
            }
            Ok(())
        })();
        if let Err(e) = res {
            let msg = format!("write failed: {e}");
            shared.event(&file, "error", msg.clone());
            shared.status.lock().unwrap()[index].error = Some(msg.clone());
            error = Some(msg);
        }
    }
    let frames = w.frames();
    if let Err(e) = w.finish() {
        error.get_or_insert(format!("finish failed: {e}"));
    }
    Outcome {
        frames,
        first_sample_sec: first_at
            .map(|f| f.saturating_duration_since(shared.started).as_secs_f64()),
        padded_frames: padded,
        clipped_chunks: clipped,
        error,
    }
}

fn dbfs(v: f64) -> f32 {
    if v <= 0.0 {
        f32::NEG_INFINITY
    } else {
        (20.0 * (v / 32768.0).log10()) as f32
    }
}

fn round_ms(s: f64) -> f64 {
    (s * 1000.0).round() / 1000.0
}

fn new_session_dir(root: &Path, now: &DateTime<Local>) -> io::Result<(PathBuf, String)> {
    let base = now.format("%Y/%m/%d/%H-%M-%S").to_string();
    for n in 1..100 {
        let id = if n == 1 {
            base.clone()
        } else {
            format!("{base}-{n}")
        };
        let dir = root.join(&id);
        if let Some(parent) = dir.parent() {
            fs::create_dir_all(parent)?;
        }
        match fs::create_dir(&dir) {
            Ok(()) => return Ok((dir, id)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("too many recordings in the same second"))
}

/// An exclusive `flock` on `path` (created if missing), held while the returned file is open;
/// `None` if another process holds it. Recording and transcription each lock their own file.
pub fn try_lock(path: &Path) -> io::Result<Option<File>> {
    let f = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    // SAFETY: flock on a valid, owned file descriptor.
    let r = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if r == 0 {
        return Ok(Some(f));
    }
    let e = io::Error::last_os_error();
    if e.raw_os_error() == Some(libc::EWOULDBLOCK) {
        Ok(None)
    } else {
        Err(e)
    }
}

#[derive(Debug)]
pub enum RecoverOutcome {
    /// Repaired and marked `recovered`.
    Recovered {
        dir: PathBuf,
        meta: Box<Metadata>,
    },
    /// Still being recorded by a live process.
    InProgress {
        dir: PathBuf,
    },
    Failed {
        dir: PathBuf,
        error: String,
    },
}

/// Finds recordings left in `recording` state by a crash and repairs them.
pub fn recover(root: &Path) -> Vec<RecoverOutcome> {
    let mut out = Vec::new();
    for (dir, meta) in metadata::list(root) {
        let Ok(meta) = meta else { continue };
        if meta.status != Status::Recording {
            continue;
        }
        out.push(match recover_one(&dir, meta) {
            Ok(Some(m)) => RecoverOutcome::Recovered {
                dir,
                meta: Box::new(m),
            },
            Ok(None) => RecoverOutcome::InProgress { dir },
            Err(e) => RecoverOutcome::Failed {
                dir,
                error: e.to_string(),
            },
        });
    }
    out
}

fn recover_one(dir: &Path, mut meta: Metadata) -> io::Result<Option<Metadata>> {
    let Some(lock) = try_lock(&dir.join(LOCK_FILE))? else {
        return Ok(None);
    };
    let mut last_write = None;
    for t in &mut meta.tracks {
        let path = dir.join(&t.file);
        if !path.exists() {
            t.error.get_or_insert("file missing after the crash".into());
            continue;
        }
        match wav::repair(&path) {
            Ok(r) => {
                t.frames = r.info.frames;
                t.duration_sec = round_ms(r.info.spec.frames_to_secs(r.info.frames));
                meta.events.push(EventMeta {
                    at_sec: t.duration_sec,
                    track: t.file.clone(),
                    kind: "recovered".into(),
                    detail: format!(
                        "header said {} frames, file holds {}; cut {} stray bytes",
                        r.frames_before, r.info.frames, r.truncated_bytes
                    ),
                });
            }
            Err(e) => t.error = Some(format!("repair failed: {e}")),
        }
        if let Ok(mt) = fs::metadata(&path).and_then(|m| m.modified()) {
            last_write = last_write.max(Some(mt));
        }
    }
    meta.status = Status::Recovered;
    meta.duration_sec = meta
        .tracks
        .iter()
        .map(|t| t.duration_sec)
        .fold(0.0, f64::max);
    meta.ended_at = last_write.map(|t| DateTime::<Local>::from(t).to_rfc3339());
    metadata::write(dir, &meta)?;
    drop(lock);
    let _ = fs::remove_file(dir.join(LOCK_FILE));
    Ok(Some(meta))
}
