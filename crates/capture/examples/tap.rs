//! Prints every capture event with its arrival time, to see how the server delivers audio.
//! Usage: cargo run -p recsky-capture --example tap -- [monitor [SINK] | input [SOURCE] | app INDEX] [SECONDS]
use recsky_capture::{Capture, CaptureEvent, Source, Spec};
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize| args.get(i).cloned();
    let (source, secs_at) = match arg(0).as_deref() {
        Some("input") => (
            Source::Input {
                source: arg(1).filter(|s| s.parse::<f64>().is_err()),
            },
            2,
        ),
        Some("app") => (
            Source::App {
                sink_input: arg(1).expect("index").parse().expect("index"),
            },
            2,
        ),
        _ => (
            Source::SystemMonitor {
                sink: arg(1).filter(|s| s.parse::<f64>().is_err()),
            },
            2,
        ),
    };
    let secs: f64 = args
        .iter()
        .skip(secs_at - 1)
        .find_map(|s| s.parse().ok())
        .unwrap_or(3.0);
    let spec = Spec::new(48_000, 2);
    let t0 = Instant::now();
    let (cap, rx) = Capture::start(source, spec, "tap").expect("start");
    println!(
        "{:>8.3}s started on {}",
        t0.elapsed().as_secs_f64(),
        cap.device()
    );
    let mut frames = 0usize;
    let deadline = t0 + Duration::from_secs_f64(secs);
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(CaptureEvent::Data { samples, at }) => {
                frames += samples.len() / 2;
                println!(
                    "{:>8.3}s data {:>6} frames, total {:.3}s of audio",
                    (at - t0).as_secs_f64(),
                    samples.len() / 2,
                    frames as f64 / 48_000.0
                );
            }
            Ok(ev) => println!("{:>8.3}s {ev:?}", t0.elapsed().as_secs_f64()),
            Err(_) => {}
        }
    }
    cap.stop();
    for ev in rx.try_iter() {
        if let CaptureEvent::Data { samples, .. } = ev {
            frames += samples.len() / 2
        }
    }
    println!(
        "{:>8.3}s stopped: {:.3}s of audio in {:.3}s",
        t0.elapsed().as_secs_f64(),
        frames as f64 / 48_000.0,
        secs
    );
}
