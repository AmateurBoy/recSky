//! `rec`: the recSky command line, for testing capture without the desktop UI.

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use recsky_recorder::{metadata, recover, wav, RecoverOutcome, Session, SessionOptions, TrackPlan};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Parser)]
#[command(
    name = "rec",
    version,
    about = "Record system audio and microphone into WAV tracks"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Show the sound server, output and input devices, and application streams.
    Probe {
        #[arg(long)]
        json: bool,
    },
    /// Record until Ctrl+C (or for --seconds).
    Record {
        /// Recordings root [default: $RECSKY_ROOT or ~/Recordings].
        #[arg(long)]
        root: Option<PathBuf>,
        /// Do not record what the computer plays.
        #[arg(long)]
        no_system: bool,
        /// Record the monitor of this output instead of following the default one.
        #[arg(long, value_name = "SINK")]
        sink: Option<String>,
        /// Do not record the microphone.
        #[arg(long)]
        no_mic: bool,
        /// Record this input instead of following the default one.
        #[arg(long, value_name = "SOURCE")]
        mic: Option<String>,
        /// Also record one application's stream on its own track (index from `rec probe`).
        #[arg(long = "app", value_name = "SINK_INPUT")]
        apps: Vec<u32>,
        #[arg(long)]
        seconds: Option<f64>,
        #[arg(long)]
        title: Option<String>,
        /// No level meter on stderr.
        #[arg(long)]
        quiet: bool,
    },
    /// List recordings, newest first.
    List {
        #[arg(long)]
        root: Option<PathBuf>,
    },
    /// Repair recordings a crash left unfinished.
    Recover {
        #[arg(long)]
        root: Option<PathBuf>,
    },
    /// Print the format and length of WAV files.
    Info { files: Vec<PathBuf> },
    /// Rebuild a WAV header from the file length.
    Repair { file: PathBuf },
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Probe { json } => probe(json),
        Cmd::Record {
            root,
            no_system,
            sink,
            no_mic,
            mic,
            apps,
            seconds,
            title,
            quiet,
        } => {
            let mut tracks = Vec::new();
            if !no_system {
                tracks.push(TrackPlan::system(sink));
            }
            if !no_mic {
                tracks.push(TrackPlan::microphone(mic));
            }
            if !apps.is_empty() {
                let sys = recsky_capture::probe()?;
                for idx in apps {
                    let app = sys.apps.iter().find(|a| a.index == idx).with_context(|| {
                        format!("no application stream #{idx}; see `rec probe`")
                    })?;
                    let name = app
                        .binary
                        .as_deref()
                        .or(app.app_name.as_deref())
                        .unwrap_or("app");
                    tracks.push(TrackPlan::app(idx, name));
                }
            }
            if tracks.is_empty() {
                bail!("nothing to record: drop --no-system or --no-mic, or add --app");
            }
            let mut opts = SessionOptions::new(root_or_default(root)?, tracks);
            opts.title = title;
            record(opts, seconds.map(Duration::from_secs_f64), quiet)
        }
        Cmd::List { root } => list(root_or_default(root)?),
        Cmd::Recover { root } => recover_cmd(root_or_default(root)?),
        Cmd::Info { files } => {
            for f in files {
                let i = wav::read_info(&f).with_context(|| f.display().to_string())?;
                println!(
                    "{}: {} Hz, {} ch, {} frames, {:.3} s{}",
                    f.display(),
                    i.spec.rate,
                    i.spec.channels,
                    i.frames,
                    i.spec.frames_to_secs(i.frames),
                    if i.rf64 { ", RF64" } else { "" }
                );
            }
            Ok(())
        }
        Cmd::Repair { file } => {
            let r = wav::repair(&file)?;
            println!(
                "{}: {} → {} frames, cut {} bytes{}",
                file.display(),
                r.frames_before,
                r.info.frames,
                r.truncated_bytes,
                if r.info.rf64 { ", RF64" } else { "" }
            );
            Ok(())
        }
    }
}

fn root_or_default(root: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(r) = root.or_else(|| std::env::var_os("RECSKY_ROOT").map(PathBuf::from)) {
        return Ok(r);
    }
    let home = std::env::var_os("HOME").context("HOME is not set")?;
    Ok(PathBuf::from(home).join("Recordings"))
}

fn probe(json: bool) -> Result<()> {
    let s = recsky_capture::probe()?;
    if json {
        println!("{}", serde_json::to_string_pretty(&s)?);
        return Ok(());
    }
    let kind = if s.is_pipewire() {
        "PipeWire (pipewire-pulse)"
    } else {
        "PulseAudio"
    };
    println!("Server: {} {} — {kind}", s.server_name, s.server_version);
    println!("\nOutputs (record their monitor with --sink):");
    for d in &s.sinks {
        let mark = if s.default_sink.as_deref() == Some(&d.name) {
            "*"
        } else {
            " "
        };
        println!(
            "{mark} {:<3} {}  [{} Hz, {} ch]  {}",
            d.index, d.name, d.rate, d.channels, d.description
        );
    }
    println!("\nInputs (--mic):");
    for d in &s.sources {
        let mark = if s.default_source.as_deref() == Some(&d.name) {
            "*"
        } else {
            " "
        };
        println!(
            "{mark} {:<3} {}  [{} Hz, {} ch]  {}",
            d.index, d.name, d.rate, d.channels, d.description
        );
    }
    println!("\nApplication streams (--app <index>):");
    if s.apps.is_empty() {
        println!("  none playing");
    }
    for a in &s.apps {
        println!(
            "  {:<4} {} ({}) — {}{}",
            a.index,
            a.app_name.as_deref().unwrap_or("?"),
            a.binary.as_deref().unwrap_or("?"),
            a.media_name.as_deref().unwrap_or(""),
            if a.corked { " [paused]" } else { "" }
        );
    }
    Ok(())
}

fn record(opts: SessionOptions, limit: Option<Duration>, quiet: bool) -> Result<()> {
    let stop = Arc::new(AtomicBool::new(false));
    let s = Arc::clone(&stop);
    ctrlc::set_handler(move || s.store(true, Ordering::SeqCst))?;

    let session = Session::start(opts)?;
    eprintln!("Recording into {}", session.dir().display());
    for t in session.status() {
        eprintln!("  {} ← {}", t.file, t.device);
    }
    eprintln!("Ctrl+C to stop.");
    let mut last_checkpoint = Instant::now();
    while !stop.load(Ordering::SeqCst) && limit.is_none_or(|l| session.elapsed() < l) {
        std::thread::sleep(Duration::from_millis(200));
        if !quiet {
            let secs = session.elapsed().as_secs();
            let mut line = format!(
                "\r{:02}:{:02}:{:02}",
                secs / 3600,
                secs / 60 % 60,
                secs % 60
            );
            for t in session.status() {
                let tag = t.file.trim_end_matches(".wav");
                let state = if t.ended.is_some() {
                    " ended"
                } else if t.error.is_some() {
                    " ERROR"
                } else {
                    ""
                };
                line.push_str(&format!(
                    "  {tag} {:>6.1} dB {}{state}",
                    t.peak_dbfs.max(-99.0),
                    meter(t.peak_dbfs)
                ));
            }
            eprint!("{line}   ");
            let _ = std::io::stderr().flush();
        }
        if last_checkpoint.elapsed() >= Duration::from_secs(5) {
            session.checkpoint()?;
            last_checkpoint = Instant::now();
        }
    }
    if !quiet {
        eprintln!();
    }
    let dir = session.dir().to_path_buf();
    let meta = session.stop()?;
    println!("{}", dir.display());
    for t in &meta.tracks {
        println!(
            "  {}: {:.2} s, {} Hz {} ch{}{}",
            t.file,
            t.duration_sec,
            t.rate,
            t.channels,
            if t.padded_frames > 0 {
                format!(", {} frames of silence inserted", t.padded_frames)
            } else {
                String::new()
            },
            t.error
                .as_deref()
                .map(|e| format!(", ERROR: {e}"))
                .unwrap_or_default()
        );
    }
    for e in &meta.events {
        println!("  {:>8.2}s {} {}: {}", e.at_sec, e.track, e.kind, e.detail);
    }
    Ok(())
}

fn meter(db: f32) -> String {
    let n = (((db.max(-60.0) + 60.0) / 60.0) * 10.0).round() as usize;
    format!("{:<10}", "▮".repeat(n.min(10)))
}

fn list(root: PathBuf) -> Result<()> {
    for (dir, meta) in metadata::list(&root) {
        match meta {
            Ok(m) => {
                let tracks: Vec<_> = m.tracks.iter().map(|t| t.file.as_str()).collect();
                println!(
                    "{}  {:>9}  {:>8.1} s  {}  {}",
                    m.id,
                    format!("{:?}", m.status).to_lowercase(),
                    m.duration_sec,
                    tracks.join(", "),
                    m.title.unwrap_or_default()
                );
            }
            Err(e) => println!("{}  unreadable metadata: {e}", dir.display()),
        }
    }
    Ok(())
}

fn recover_cmd(root: PathBuf) -> Result<()> {
    let outcomes = recover(&root);
    if outcomes.is_empty() {
        println!("nothing to recover under {}", root.display());
    }
    for o in outcomes {
        match o {
            RecoverOutcome::Recovered { dir, meta } => {
                println!("recovered {} ({:.1} s)", dir.display(), meta.duration_sec)
            }
            RecoverOutcome::InProgress { dir } => println!("still recording: {}", dir.display()),
            RecoverOutcome::Failed { dir, error } => println!("FAILED {}: {error}", dir.display()),
        }
    }
    Ok(())
}
