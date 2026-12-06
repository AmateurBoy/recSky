//! Audio capture through the PulseAudio protocol.
//!
//! One code path serves both Ubuntu 22.04 (native PulseAudio) and 24.04 (PipeWire with
//! pipewire-pulse): both speak the same protocol through `libpulse`.
//!
//! - [`probe`] lists the server, output devices (sinks), input devices (sources) and the
//!   playback streams of applications (sink inputs).
//! - [`Capture::start`] opens one record stream on its own thread and delivers
//!   [`CaptureEvent`]s: interleaved signed 16-bit samples plus routing events.
//!
//! A capture keeps following its target: "everything the computer plays" moves to the monitor of
//! the new default output when that changes, an input moves with the default input, and a stream
//! the server kills is reconnected. An application stream ends when the application closes it.

mod pulse;

use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub use pulse::probe;

/// What to record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Source {
    /// Everything played through an output device: the monitor of a sink.
    /// `None` follows the default output.
    SystemMonitor { sink: Option<String> },
    /// An input device such as a microphone. `None` follows the default input.
    Input { source: Option<String> },
    /// One application's playback stream, by sink input index (see [`AudioSystem::apps`]).
    App {
        #[serde(rename = "sinkInput")]
        sink_input: u32,
    },
}

/// Sample format of a capture: always interleaved signed 16-bit little endian.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Spec {
    pub rate: u32,
    pub channels: u8,
}

impl Spec {
    pub const fn new(rate: u32, channels: u8) -> Self {
        Self { rate, channels }
    }
    pub fn frame_bytes(&self) -> usize {
        self.channels as usize * 2
    }
}

/// Something that happened on a capture stream, in order.
#[derive(Debug)]
pub enum CaptureEvent {
    /// Interleaved samples, a whole number of frames.
    Data { samples: Vec<i16>, at: Instant },
    /// The server dropped data because it was not read in time (should not happen).
    Overflow,
    /// The server reported a hole of this many bytes in the recorded data.
    Hole { bytes: usize },
    /// The stream now records from another device.
    Moved { device: String, reason: String },
    /// The stream was lost and opened again; samples between `lost_at` and now are missing.
    Reconnected {
        device: String,
        lost_at: Instant,
        reason: String,
    },
    /// The stream is gone for good; no more events follow.
    Ended { reason: String },
}

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("cannot reach the sound server: {0}")]
    Connect(String),
    #[error("cannot open the record stream: {0}")]
    Stream(String),
    #[error("{0}")]
    Other(String),
}

/// The sound server and what it offers, as [`probe`] saw it.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioSystem {
    /// "pulseaudio" on native PulseAudio; pipewire-pulse names itself
    /// "PulseAudio (on PipeWire x.y.z)".
    pub server_name: String,
    pub server_version: String,
    pub default_sink: Option<String>,
    pub default_source: Option<String>,
    pub sinks: Vec<Device>,
    /// Input devices; monitors of sinks are left out (see [`Device::monitor`] on sinks).
    pub sources: Vec<Device>,
    pub apps: Vec<AppStream>,
}

impl AudioSystem {
    pub fn is_pipewire(&self) -> bool {
        self.server_name.contains("PipeWire")
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub index: u32,
    pub name: String,
    pub description: String,
    pub rate: u32,
    pub channels: u8,
    /// For a sink: the name of its monitor source.
    pub monitor: Option<String>,
}

/// An application's playback stream (a sink input).
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppStream {
    pub index: u32,
    pub sink: u32,
    pub app_name: Option<String>,
    pub binary: Option<String>,
    pub media_name: Option<String>,
    pub corked: bool,
}

/// A running capture. Dropping it stops the stream.
pub struct Capture {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    device: String,
}

impl Capture {
    /// Connects to the sound server, opens the stream and waits until it records.
    /// Returns the capture and the receiver of its events.
    pub fn start(
        source: Source,
        spec: Spec,
        label: &str,
    ) -> Result<(Capture, Receiver<CaptureEvent>), CaptureError> {
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let thread_stop = Arc::clone(&stop);
        let label = label.to_string();
        let thread = std::thread::Builder::new()
            .name(format!("capture-{label}"))
            .spawn(move || pulse::run_capture(source, spec, &label, thread_stop, tx, ready_tx))
            .map_err(|e| CaptureError::Other(e.to_string()))?;
        match ready_rx.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok(device)) => Ok((
                Capture {
                    stop,
                    thread: Some(thread),
                    device,
                },
                rx,
            )),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => {
                stop.store(true, Ordering::SeqCst);
                Err(CaptureError::Stream(
                    "the stream did not start within 10 s".into(),
                ))
            }
        }
    }

    /// The device the stream recorded from when it started.
    pub fn device(&self) -> &str {
        &self.device
    }

    /// Stops the stream and waits for its thread. The event receiver then drains and closes.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.shutdown();
    }
}
