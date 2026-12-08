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
    /// Transcribe recordings (folders with metadata.json) into transcript.txt and transcript.json.
    Transcribe {
        dirs: Vec<PathBuf>,
        /// auto (Russian or English for every chunk), ru or en.
        #[arg(long, default_value = "auto")]
        language: String,
        /// auto (the discrete GPU if there is one), gpu or cpu.
        #[arg(long, default_value = "auto")]
        device: String,
        /// A model id from `rec models` [default: large-v3-turbo-q5_0 on a GPU, small on the CPU].
        #[arg(long)]
        model: Option<String>,
        /// Start over instead of going on from an unfinished run.
        #[arg(long)]
        fresh: bool,
    },
    /// List the whisper models and GPUs, or download a model.
    Models {
        /// Download this model id.
        #[arg(long)]
        download: Option<String>,
    },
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
        Cmd::Transcribe {
            dirs,
            language,
            device,
            model,
            fresh,
        } => transcribe(dirs, &language, &device, model, fresh),
        Cmd::Models { download } => models_cmd(download),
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
    root.or_else(recsky_recorder::default_root)
        .context("HOME is not set: pass --root or set RECSKY_ROOT")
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

fn transcribe(
    dirs: Vec<PathBuf>,
    language: &str,
    device: &str,
    model: Option<String>,
    fresh: bool,
) -> Result<()> {
    use recsky_transcribe::{job, Device, Language, Stage};
    let language = match language {
        "auto" => Language::Auto,
        "ru" => Language::Ru,
        "en" => Language::En,
        l => bail!("--language auto, ru or en, not {l}"),
    };
    let device = match device {
        "auto" => Device::Auto,
        "gpu" => Device::Gpu,
        "cpu" => Device::Cpu,
        d => bail!("--device auto, gpu or cpu, not {d}"),
    };
    if dirs.is_empty() {
        bail!("give one or more recording folders");
    }
    let transcriber = job::find_transcriber()
        .context("recsky-transcriber not found: build it with `cargo build -p recsky-transcriber`, or set RECSKY_TRANSCRIBER")?;
    let opts = job::Options {
        language,
        device,
        model,
        transcriber,
        models_dir: recsky_transcribe::models::models_dir(),
        threads: None,
        fresh,
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let c = Arc::clone(&cancel);
    ctrlc::set_handler(move || c.store(true, Ordering::SeqCst))?;
    let mut failed = 0;
    for dir in dirs {
        let mut last = String::new();
        let mut on = |p: &job::Progress| {
            let line = match p.stage {
                Stage::Downloading => p
                    .download
                    .as_ref()
                    .map(|d| {
                        format!(
                            "downloading {} {:.0}%",
                            d.file,
                            d.done as f64 * 100.0 / d.total.max(1) as f64
                        )
                    })
                    .unwrap_or_default(),
                Stage::Transcribing => format!(
                    "{:.0}% ({:.0} of {:.0} s) on {}",
                    p.done_sec * 100.0 / p.total_sec.max(1e-9),
                    p.done_sec,
                    p.total_sec,
                    p.device.as_deref().unwrap_or("?")
                ),
                s => format!("{s:?}").to_lowercase(),
            };
            if line != last {
                eprint!("\r\x1b[K{}: {line}", dir.display());
                if let Some(f) = &p.fallback {
                    eprint!(" (GPU failed: {f})");
                }
                let _ = std::io::stderr().flush();
                last = line;
            }
        };
        let result = job::run(&dir, &opts, &mut on, &cancel);
        eprintln!();
        match result {
            Ok(o) => {
                let audio = metadata::read(&dir).map(|m| m.duration_sec).unwrap_or(0.0);
                println!(
                    "{}: {} sentences, {} on {} ({}), {:.1} s for {:.1} s of audio (RTF {:.3})",
                    dir.join("transcript.txt").display(),
                    o.sentences,
                    if o.languages.is_empty() {
                        "-".into()
                    } else {
                        o.languages.join("+")
                    },
                    o.device,
                    o.model,
                    o.elapsed_sec,
                    audio,
                    o.elapsed_sec / audio.max(1e-9)
                );
            }
            Err(job::JobError::Cancelled) => bail!("cancelled"),
            Err(e) => {
                eprintln!("{}: {e}", dir.display());
                failed += 1;
            }
        }
    }
    if failed > 0 {
        bail!("{failed} recording(s) failed");
    }
    Ok(())
}

fn models_cmd(download: Option<String>) -> Result<()> {
    use recsky_transcribe::{job, models};
    let dir = models::models_dir();
    if let Some(id) = download {
        let m = if id == models::VAD.id {
            &models::VAD
        } else {
            models::find(&id).with_context(|| format!("unknown model {id}; see `rec models`"))?
        };
        let cancel = AtomicBool::new(false);
        let p = models::ensure(
            &dir,
            m,
            &mut |done, total| {
                eprint!(
                    "\r{}: {:.0}% of {} MB",
                    m.file,
                    done as f64 * 100.0 / total.max(1) as f64,
                    total / 1_000_000
                );
                let _ = std::io::stderr().flush();
            },
            &cancel,
        )?;
        eprintln!();
        println!("{}", p.display());
        return Ok(());
    }
    println!("models in {}:", dir.display());
    for m in models::MODELS.iter().chain([&models::VAD]) {
        println!(
            "  {:<22} {:>5.1} MB  {}  {}",
            m.id,
            m.size as f64 / 1e6,
            if models::is_present(&dir, m) {
                "present "
            } else {
                "missing "
            },
            m.title
        );
    }
    match job::find_transcriber() {
        Some(t) => match job::probe(&t) {
            Ok(p) => {
                println!(
                    "{} (whisper.cpp {}, {}):",
                    t.display(),
                    p.whisper,
                    if p.gpu_build {
                        "Vulkan build"
                    } else {
                        "CPU-only build"
                    }
                );
                for g in &p.gpus {
                    println!(
                        "  GPU {}: {}{} ({} of {} MiB free){}",
                        g.index,
                        g.name,
                        if g.integrated { ", integrated" } else { "" },
                        g.free_mib,
                        g.total_mib,
                        if Some(g.index) == p.preferred_gpu {
                            "  <- used"
                        } else {
                            ""
                        }
                    );
                }
                if p.preferred_gpu.is_none() {
                    println!("  no discrete GPU: transcription runs on the CPU");
                }
            }
            Err(e) => println!("{e}"),
        },
        None => println!("recsky-transcriber not found"),
    }
    Ok(())
}
