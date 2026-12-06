//! Integration tests against the running sound server (PulseAudio or pipewire-pulse).
//!
//! They load throw-away null sinks (`module-null-sink`), play test tones into them with `pacat`
//! and record their monitors, so no real device or microphone is involved. Every sink is unloaded
//! when its test ends. Run them with:
//!
//! ```text
//! cargo test -p rec --test pulse -- --ignored --test-threads=1
//! ```
//!
//! `device_removed_keeps_recording` is the exception: after the test sink goes away the track
//! moves to the default output's monitor for about a second, into a temporary folder that is
//! deleted at the end of the test.

use recsky_recorder::{metadata, wav, Session, SessionOptions, Status, TrackPlan};
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::Duration;

const RATE: u32 = 48_000;
/// A fresh null sink sleeps on a ~2 s timer before it honours low latency requests; a monitor
/// opened earlier gets its first audio only then. Real devices start in ~0.1 s.
const SINK_WARMUP: Duration = Duration::from_millis(2300);

struct NullSink {
    name: String,
    module: Option<u32>,
}

impl NullSink {
    fn new(tag: &str) -> Self {
        let name = format!("recsky_test_{tag}_{}", std::process::id());
        let out = Command::new("pactl")
            .args([
                "load-module",
                "module-null-sink",
                &format!("sink_name={name}"),
                &format!("sink_properties=device.description={name}"),
            ])
            .output()
            .expect("pactl");
        assert!(
            out.status.success(),
            "load-module: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let module = String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse()
            .expect("module index");
        Self {
            name,
            module: Some(module),
        }
    }

    fn unload(&mut self) {
        if let Some(m) = self.module.take() {
            let _ = Command::new("pactl")
                .args(["unload-module", &m.to_string()])
                .status();
        }
    }
}

impl Drop for NullSink {
    fn drop(&mut self) {
        self.unload();
    }
}

/// A `pacat` player, stopped when dropped.
struct Tone(Child);

impl Drop for Tone {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Plays a stereo sine into `sink` for `secs` seconds at `amp` (0..1) through `pacat`.
fn play_tone(sink: &str, client: &str, freq: f64, amp: f64, secs: f64) -> Tone {
    let mut child = Command::new("pacat")
        .args([
            "--playback",
            &format!("--device={sink}"),
            &format!("--client-name={client}"),
            &format!("--stream-name={client}"),
            "--format=s16le",
            &format!("--rate={RATE}"),
            "--channels=2",
            "--raw",
            // Like an ordinary player; pacat's default of 2 s makes the sink render in 2 s blocks.
            "--latency-msec=50",
        ])
        .stdin(Stdio::piped())
        .spawn()
        .expect("pacat");
    let mut stdin = child.stdin.take().unwrap();
    let frames = (secs * RATE as f64) as usize;
    std::thread::spawn(move || {
        let mut buf = Vec::with_capacity(frames * 4);
        for i in 0..frames {
            let v = (amp
                * 32767.0
                * (2.0 * std::f64::consts::PI * freq * i as f64 / RATE as f64).sin())
                as i16;
            buf.extend_from_slice(&v.to_le_bytes());
            buf.extend_from_slice(&v.to_le_bytes());
        }
        let _ = stdin.write_all(&buf);
    });
    Tone(child)
}

/// Channel 0 of a recSky WAV file.
fn read_channel0(path: &Path) -> Vec<f64> {
    let info = wav::read_info(path).unwrap();
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    let ch = info.spec.channels as usize;
    bytes[wav::HEADER_LEN as usize..]
        .chunks_exact(2 * ch)
        .map(|f| i16::from_le_bytes([f[0], f[1]]) as f64 / 32768.0)
        .collect()
}

/// Relative power of `freq` in `x` (Goertzel).
fn power(x: &[f64], freq: f64) -> f64 {
    let w = 2.0 * std::f64::consts::PI * freq / RATE as f64;
    let c = 2.0 * w.cos();
    let (mut s1, mut s2) = (0.0, 0.0);
    for &v in x {
        let s = v + c * s1 - s2;
        s2 = s1;
        s1 = s;
    }
    (s1 * s1 + s2 * s2 - c * s1 * s2) / x.len() as f64
}

fn peak_dbfs(x: &[f64]) -> f64 {
    20.0 * x.iter().fold(0.0f64, |m, v| m.max(v.abs())).log10()
}

fn last_second(x: &[f64]) -> &[f64] {
    &x[x.len().saturating_sub(RATE as usize)..]
}

fn record_for(
    opts: SessionOptions,
    d: Duration,
) -> (std::path::PathBuf, recsky_recorder::Metadata) {
    let s = Session::start(opts).expect("session");
    sleep(d);
    let dir = s.dir().to_path_buf();
    (dir, s.stop().expect("stop"))
}

#[test]
#[ignore = "needs a running sound server; see the module docs"]
fn tone_on_a_null_sink_is_recorded_in_real_time() {
    let sink = NullSink::new("tone");
    let tone = play_tone(&sink.name, "recsky-test-tone", 1000.0, 0.5, 6.0);
    sleep(SINK_WARMUP);
    let root = tempfile::tempdir().unwrap();
    let opts = SessionOptions::new(
        root.path(),
        vec![TrackPlan::system(Some(sink.name.clone()))],
    );
    let (dir, meta) = record_for(opts, Duration::from_secs(2));
    drop(tone);

    assert_eq!(meta.status, Status::Completed);
    let t = &meta.tracks[0];
    assert_eq!(t.device, format!("{}.monitor", sink.name));
    assert!(
        (t.duration_sec - 2.0).abs() < 0.2,
        "duration {}",
        t.duration_sec
    );
    // Only the few milliseconds before the first chunk are filled with silence.
    assert!(
        t.padded_frames < RATE as u64 * 15 / 100,
        "padded {} frames",
        t.padded_frames
    );
    let x = read_channel0(&dir.join(&t.file));
    let tail = last_second(&x);
    assert!(
        power(tail, 1000.0) > 1000.0 * power(tail, 1700.0),
        "1 kHz must dominate"
    );
    let peak = peak_dbfs(tail);
    assert!(
        (peak + 6.0).abs() < 1.5,
        "peak {peak:.1} dBFS, expected about -6"
    );
    // metadata.json on disk matches what stop() returned
    assert_eq!(metadata::read(&dir).unwrap().tracks[0].frames, t.frames);
}

#[test]
#[ignore = "needs a running sound server; see the module docs"]
fn app_track_holds_only_that_application() {
    let sink = NullSink::new("apps");
    let a = play_tone(&sink.name, "recsky-test-a", 1000.0, 0.4, 6.0);
    let b = play_tone(&sink.name, "recsky-test-b", 1500.0, 0.4, 6.0);
    sleep(SINK_WARMUP);
    let sys = recsky_capture::probe().unwrap();
    let app_a = sys
        .apps
        .iter()
        .find(|x| x.app_name.as_deref() == Some("recsky-test-a"))
        .expect("stream of player A");
    let root = tempfile::tempdir().unwrap();
    let opts = SessionOptions::new(
        root.path(),
        vec![
            TrackPlan::system(Some(sink.name.clone())),
            TrackPlan::app(app_a.index, "player-a"),
        ],
    );
    let (dir, meta) = record_for(opts, Duration::from_secs(2));
    drop((a, b));

    let mix = read_channel0(&dir.join(&meta.tracks[0].file));
    let only_a = read_channel0(&dir.join(&meta.tracks[1].file));
    let (mix, only_a) = (last_second(&mix), last_second(&only_a));
    assert!(
        power(mix, 1000.0) > 0.01 && power(mix, 1500.0) > 0.01,
        "the mix has both players"
    );
    assert!(
        power(only_a, 1000.0) > 1000.0 * power(only_a, 1500.0),
        "the app track has only player A"
    );
    assert!(
        (meta.tracks[1].duration_sec - 2.0).abs() < 0.3,
        "app duration {}",
        meta.tracks[1].duration_sec
    );
}

#[test]
#[ignore = "needs a running sound server; records the default output's monitor for ~1 s; see the module docs"]
fn device_removed_keeps_recording() {
    let mut sink = NullSink::new("gone");
    let tone = play_tone(&sink.name, "recsky-test-gone", 1000.0, 0.4, 5.0);
    sleep(SINK_WARMUP);
    let root = tempfile::tempdir().unwrap();
    let opts = SessionOptions::new(
        root.path(),
        vec![TrackPlan::system(Some(sink.name.clone()))],
    );
    let s = Session::start(opts).unwrap();
    sleep(Duration::from_millis(1200));
    sink.unload();
    sleep(Duration::from_millis(1300));
    let meta = s.stop().unwrap();
    drop(tone);

    let t = &meta.tracks[0];
    let moved = meta
        .events
        .iter()
        .find(|e| e.kind == "moved" || e.kind == "reconnected");
    let moved = moved.unwrap_or_else(|| panic!("no move or reconnect event: {:?}", meta.events));
    assert!(
        !moved.detail.contains(&sink.name),
        "must leave the removed sink: {}",
        moved.detail
    );
    assert!(
        moved.detail.contains(".monitor"),
        "must stay on a monitor, not the microphone: {}",
        moved.detail
    );
    assert!(
        (t.duration_sec - 2.5).abs() < 0.35,
        "track must keep real time, got {} s",
        t.duration_sec
    );
}

#[test]
#[ignore = "needs a running sound server; see the module docs"]
fn kill_dash_nine_then_recover() {
    let sink = NullSink::new("kill");
    let tone = play_tone(&sink.name, "recsky-test-kill", 440.0, 0.4, 10.0);
    sleep(SINK_WARMUP);
    let root = tempfile::tempdir().unwrap();
    let mut rec = Command::new(env!("CARGO_BIN_EXE_rec"))
        .args([
            "record",
            "--no-mic",
            "--quiet",
            "--seconds",
            "30",
            "--sink",
            &sink.name,
        ])
        .arg("--root")
        .arg(root.path())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    sleep(Duration::from_millis(3500));
    rec.kill().unwrap(); // SIGKILL: no chance to finish the files
    rec.wait().unwrap();
    drop(tone);

    let listed = metadata::list(root.path());
    assert_eq!(listed.len(), 1);
    let dir = listed[0].0.clone();
    assert_eq!(listed[0].1.as_ref().unwrap().status, Status::Recording);

    let out = Command::new(env!("CARGO_BIN_EXE_rec"))
        .args(["recover", "--root"])
        .arg(root.path())
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("recovered"));

    let meta = metadata::read(&dir).unwrap();
    assert_eq!(meta.status, Status::Recovered);
    let t = &meta.tracks[0];
    assert!(t.duration_sec > 2.8, "kept {} s of 3.5", t.duration_sec);
    assert_eq!(wav::read_info(&dir.join(&t.file)).unwrap().frames, t.frames);
    assert!(!dir.join(".recording.lock").exists());
    let x = read_channel0(&dir.join(&t.file));
    let tail = last_second(&x);
    assert!(
        power(tail, 440.0) > 1000.0 * power(tail, 1000.0),
        "the recovered audio is the tone"
    );
}
