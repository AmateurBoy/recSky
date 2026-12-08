//! Phase 0 spike: whisper.cpp through `whisper-rs` on this machine (RTX 3050 Ti 4 GB through Vulkan,
//! or the CPU). Answers: how fast (RTF), how much VRAM, and whether per-chunk language detection
//! keeps English inside Russian speech English.
//!
//! - `devices` lists the GPUs ggml's Vulkan backend sees.
//! - `run` transcribes one 16 kHz mono WAV and writes a JSON result:
//!   - `--mode full`: one `whisper_full` over the whole file; `--lang auto` lets whisper pick one
//!     language from the first 30 s for everything;
//!   - `--mode vad`: Silero VAD splits speech into chunks of at most `--max-chunk` seconds at
//!     pauses; with `--lang auto` each chunk gets its own language, chosen between ru and en only.
//! - `report` turns a folder of results into a markdown table: speed, VRAM, the character error
//!   rate against a reference result of the same audio, and for audio with a `.blocks.json`
//!   (known ru/en stretches) how much of each stretch came out in its own script.

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState,
    WhisperVadContext, WhisperVadContextParams, WhisperVadParams,
};

const RATE: usize = 16_000;

#[derive(Parser)]
#[command(name = "whisper-bench")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Full,
    Vad,
}

#[derive(Subcommand)]
enum Cmd {
    /// GPUs the Vulkan backend sees, in ggml's order (discrete first).
    Devices,
    /// Transcribe one file and write the result as JSON.
    Run {
        #[arg(long)]
        model: PathBuf,
        /// 16 kHz mono 16-bit WAV.
        #[arg(long)]
        audio: PathBuf,
        /// Run on the GPU (Vulkan build) or the CPU.
        #[arg(long, default_value = "gpu")]
        backend: String,
        #[arg(long, default_value_t = 0)]
        gpu_device: i32,
        #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
        flash_attn: bool,
        #[arg(long, default_value_t = 8)]
        threads: i32,
        /// auto, ru or en.
        #[arg(long, default_value = "auto")]
        lang: String,
        #[arg(long, value_enum, default_value = "full")]
        mode: Mode,
        /// Beam size; 1 is greedy.
        #[arg(long, default_value_t = 1)]
        beam: i32,
        #[arg(long)]
        vad_model: Option<PathBuf>,
        #[arg(long, default_value_t = 30.0)]
        max_chunk: f32,
        /// Start each transcription with a short punctuated prompt in its language
        /// (large-v3-turbo drops punctuation in English without one).
        #[arg(long)]
        prompt: bool,
        #[arg(long)]
        label: String,
        #[arg(long)]
        out: PathBuf,
    },
    /// A markdown table of every result in a folder.
    Report {
        dir: PathBuf,
        /// Labels whose text is the reference for an audio file, comma-separated; the first one
        /// that exists for that file is used.
        #[arg(long)]
        reference: String,
    },
}

#[derive(Serialize, Deserialize, Clone)]
struct Segment {
    start: f64,
    end: f64,
    text: String,
}

#[derive(Serialize, Deserialize, Clone)]
struct Chunk {
    start: f64,
    end: f64,
    /// The language used for this chunk.
    lang: String,
    /// whisper's own top language over all languages, and the ru/en probabilities.
    top: String,
    p_ru: f32,
    p_en: f32,
}

#[derive(Serialize, Deserialize)]
struct RunResult {
    label: String,
    model: String,
    audio: String,
    backend: String,
    device: String,
    flash_attn: bool,
    threads: i32,
    beam: i32,
    #[serde(default)]
    prompt: bool,
    mode: Mode,
    lang: String,
    audio_sec: f64,
    load_sec: f64,
    vad_sec: f64,
    detect_sec: f64,
    transcribe_sec: f64,
    /// Everything after loading: VAD + detection + transcription.
    wall_sec: f64,
    rtf: f64,
    vram_baseline_mib: Option<u64>,
    vram_peak_mib: Option<u64>,
    /// The language whisper settled on in `full` mode.
    detected: Option<String>,
    chunks: Vec<Chunk>,
    segments: Vec<Segment>,
    text: String,
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Devices => devices(),
        Cmd::Run {
            model,
            audio,
            backend,
            gpu_device,
            flash_attn,
            threads,
            lang,
            mode,
            beam,
            vad_model,
            max_chunk,
            prompt,
            label,
            out,
        } => {
            let r = run(RunArgs {
                model: &model,
                audio: &audio,
                gpu: match backend.as_str() {
                    "gpu" => true,
                    "cpu" => false,
                    b => bail!("--backend gpu or cpu, not {b}"),
                },
                gpu_device,
                flash_attn,
                threads,
                lang: &lang,
                mode,
                beam,
                vad_model: vad_model.as_deref(),
                max_chunk,
                prompt,
                label: &label,
            })?;
            if let Some(dir) = out.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(&out, serde_json::to_vec_pretty(&r)?)?;
            eprintln!(
                "{}: {:.1} s audio in {:.1} s (RTF {:.3}), load {:.1} s, VRAM peak {} MiB",
                r.label,
                r.audio_sec,
                r.wall_sec,
                r.rtf,
                r.load_sec,
                r.vram_peak_mib
                    .zip(r.vram_baseline_mib)
                    .map(|(p, b)| format!("+{}", p.saturating_sub(b)))
                    .unwrap_or_else(|| "?".into())
            );
            Ok(())
        }
        Cmd::Report { dir, reference } => report(&dir, &reference),
    }
}

fn devices() -> Result<()> {
    println!("whisper.cpp {}", whisper_rs::get_whisper_version());
    println!("{}", whisper_rs::print_system_info());
    #[cfg(feature = "vulkan")]
    for d in whisper_rs::vulkan::list_devices() {
        println!(
            "vulkan {}: {} ({} / {} MiB free)",
            d.id,
            d.name,
            d.vram.free >> 20,
            d.vram.total >> 20
        );
    }
    Ok(())
}

struct RunArgs<'a> {
    model: &'a Path,
    audio: &'a Path,
    gpu: bool,
    gpu_device: i32,
    flash_attn: bool,
    threads: i32,
    lang: &'a str,
    mode: Mode,
    beam: i32,
    vad_model: Option<&'a Path>,
    max_chunk: f32,
    prompt: bool,
    label: &'a str,
}

/// Punctuated openers: whisper continues in the style of its prompt.
fn prompt_for(lang: &str) -> Option<&'static str> {
    match lang {
        "ru" => Some("Здравствуйте. Это запись разговора, давайте начнём."),
        "en" => Some("Hello, everyone. This is a recording of our call, so let's begin."),
        _ => None,
    }
}

fn run(a: RunArgs) -> Result<RunResult> {
    let samples = read_wav(a.audio)?;
    let audio_sec = samples.len() as f64 / RATE as f64;
    let vram = VramWatch::start();

    let t = Instant::now();
    let mut cp = WhisperContextParameters::default();
    cp.use_gpu(a.gpu)
        .gpu_device(a.gpu_device)
        .flash_attn(a.flash_attn);
    let ctx = WhisperContext::new_with_params(a.model.to_str().context("model path")?, cp)
        .context("load the model")?;
    let mut state = ctx.create_state().context("create state")?;
    let load_sec = t.elapsed().as_secs_f64();

    let device = if a.gpu {
        gpu_name(a.gpu_device)
    } else {
        "cpu".to_string()
    };
    let params = |lang: Option<&'static str>| {
        let mut p = if a.beam > 1 {
            FullParams::new(SamplingStrategy::BeamSearch {
                beam_size: a.beam,
                patience: -1.0,
            })
        } else {
            FullParams::new(SamplingStrategy::Greedy { best_of: 1 })
        };
        p.set_n_threads(a.threads);
        p.set_translate(false);
        p.set_language(lang);
        if a.prompt {
            if let Some(text) = lang.and_then(prompt_for) {
                p.set_initial_prompt(text);
            }
        }
        p.set_print_progress(false);
        p.set_print_realtime(false);
        p.set_print_special(false);
        p.set_print_timestamps(false);
        p
    };
    let fixed: Option<&'static str> = match a.lang {
        "auto" => None,
        "ru" => Some("ru"),
        "en" => Some("en"),
        l => bail!("--lang auto, ru or en, not {l}"),
    };

    let started = Instant::now();
    let mut segments = Vec::new();
    let mut chunks = Vec::new();
    let mut detected = None;
    let (mut vad_sec, mut detect_sec, mut transcribe_sec) = (0.0, 0.0, 0.0);
    match a.mode {
        Mode::Full => {
            let t = Instant::now();
            // `None` would mean "en" in whisper.cpp; "auto" asks it to detect.
            state
                .full(params(Some(fixed.unwrap_or("auto"))), &samples)
                .context("transcribe")?;
            transcribe_sec = t.elapsed().as_secs_f64();
            detected = whisper_rs::get_lang_str(state.full_lang_id_from_state()).map(String::from);
            collect(&state, 0.0, &mut segments)?;
        }
        Mode::Vad => {
            let vad_model = a.vad_model.context("--mode vad needs --vad-model")?;
            let t = Instant::now();
            let spans = speech_chunks(vad_model, &samples, a.max_chunk, a.threads)?;
            vad_sec = t.elapsed().as_secs_f64();
            for (s, e) in spans {
                let pcm = &samples[s..e];
                let start = s as f64 / RATE as f64;
                let (lang, top, p_ru, p_en) = match fixed {
                    Some(l) => (l, String::new(), 0.0, 0.0),
                    None => {
                        let t = Instant::now();
                        let d = detect_ru_en(&mut state, pcm, a.threads)?;
                        detect_sec += t.elapsed().as_secs_f64();
                        d
                    }
                };
                chunks.push(Chunk {
                    start,
                    end: e as f64 / RATE as f64,
                    lang: lang.to_string(),
                    top,
                    p_ru,
                    p_en,
                });
                let t = Instant::now();
                state.full(params(Some(lang)), pcm).context("transcribe")?;
                transcribe_sec += t.elapsed().as_secs_f64();
                collect(&state, start, &mut segments)?;
            }
        }
    }
    let wall_sec = started.elapsed().as_secs_f64();
    let (vram_baseline_mib, vram_peak_mib) = vram.stop();
    let text = segments
        .iter()
        .map(|s| s.text.trim())
        .collect::<Vec<_>>()
        .join(" ");
    Ok(RunResult {
        label: a.label.into(),
        model: file_name(a.model),
        audio: a.audio.display().to_string(),
        backend: if a.gpu { "vulkan".into() } else { "cpu".into() },
        device,
        flash_attn: a.flash_attn,
        threads: a.threads,
        beam: a.beam,
        prompt: a.prompt,
        mode: a.mode,
        lang: a.lang.into(),
        audio_sec,
        load_sec,
        vad_sec,
        detect_sec,
        transcribe_sec,
        wall_sec,
        rtf: wall_sec / audio_sec,
        vram_baseline_mib,
        vram_peak_mib,
        detected,
        chunks,
        segments,
        text,
    })
}

fn collect(state: &WhisperState, offset: f64, out: &mut Vec<Segment>) -> Result<()> {
    for seg in state.as_iter() {
        out.push(Segment {
            start: offset + seg.start_timestamp() as f64 / 100.0,
            end: offset + seg.end_timestamp() as f64 / 100.0,
            text: seg.to_str_lossy()?.into_owned(),
        });
    }
    Ok(())
}

/// The language of one chunk, between Russian and English only: Ukrainian or Bulgarian guesses on
/// Russian speech must not win.
fn detect_ru_en(
    state: &mut WhisperState,
    pcm: &[f32],
    threads: i32,
) -> Result<(&'static str, String, f32, f32)> {
    state
        .pcm_to_mel(pcm, threads as usize)
        .context("mel for language detection")?;
    let (top, probs) = state
        .lang_detect(0, threads as usize)
        .context("detect the language")?;
    let ru = whisper_rs::get_lang_id("ru").unwrap() as usize;
    let en = whisper_rs::get_lang_id("en").unwrap() as usize;
    let lang = if probs[ru] >= probs[en] { "ru" } else { "en" };
    Ok((
        lang,
        whisper_rs::get_lang_str(top).unwrap_or("?").to_string(),
        probs[ru],
        probs[en],
    ))
}

/// Speech stretches from Silero VAD, merged into chunks of at most `max_chunk` seconds that start
/// and end at pauses; a single stretch longer than that is cut into equal parts.
fn speech_chunks(
    vad_model: &Path,
    samples: &[f32],
    max_chunk: f32,
    threads: i32,
) -> Result<Vec<(usize, usize)>> {
    let mut cp = WhisperVadContextParams::new();
    cp.set_n_threads(threads);
    cp.set_use_gpu(false);
    let mut vad = WhisperVadContext::new(vad_model.to_str().context("VAD path")?, cp)
        .context("load the VAD model")?;
    let mut vp = WhisperVadParams::new();
    vp.set_min_silence_duration(300);
    vp.set_speech_pad(200);
    let segs: Vec<(usize, usize)> = vad
        .segments_from_samples(vp, samples)
        .context("VAD")?
        .map(|s| {
            let a = ((s.start as f64 / 100.0) * RATE as f64) as usize;
            let b = ((s.end as f64 / 100.0) * RATE as f64) as usize;
            (a.min(samples.len()), b.min(samples.len()))
        })
        .filter(|(a, b)| b > a)
        .collect();
    let max = (max_chunk * RATE as f32) as usize;
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (a, b) in segs {
        if b - a > max {
            let parts = (b - a).div_ceil(max);
            let step = (b - a).div_ceil(parts);
            for i in 0..parts {
                out.push((a + i * step, (a + (i + 1) * step).min(b)));
            }
            continue;
        }
        match out.last_mut() {
            Some(last) if b - last.0 <= max => last.1 = b,
            _ => out.push((a, b)),
        }
    }
    Ok(out)
}

fn read_wav(path: &Path) -> Result<Vec<f32>> {
    let mut r = hound::WavReader::open(path).with_context(|| path.display().to_string())?;
    let spec = r.spec();
    if spec.sample_rate as usize != RATE || spec.channels != 1 || spec.bits_per_sample != 16 {
        bail!(
            "{}: need 16 kHz mono 16-bit, got {} Hz {} ch {} bit",
            path.display(),
            spec.sample_rate,
            spec.channels,
            spec.bits_per_sample
        );
    }
    r.samples::<i16>()
        .map(|s| Ok(s? as f32 / 32768.0))
        .collect()
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(feature = "vulkan")]
fn gpu_name(id: i32) -> String {
    whisper_rs::vulkan::list_devices()
        .into_iter()
        .find(|d| d.id == id)
        .map(|d| d.name)
        .unwrap_or_else(|| format!("vulkan {id}"))
}

#[cfg(not(feature = "vulkan"))]
fn gpu_name(_id: i32) -> String {
    "no GPU backend in this build".into()
}

/// Polls `nvidia-smi` every 200 ms for the memory in use on the NVIDIA GPU.
struct VramWatch {
    stop: Arc<AtomicBool>,
    peak: Arc<AtomicU64>,
    baseline: Option<u64>,
    thread: Option<std::thread::JoinHandle<()>>,
}

fn vram_used() -> Option<u64> {
    let out = Command::new("nvidia-smi")
        .args(["--query-gpu=memory.used", "--format=csv,noheader,nounits"])
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()?
        .trim()
        .parse()
        .ok()
}

impl VramWatch {
    fn start() -> Self {
        let baseline = vram_used();
        let stop = Arc::new(AtomicBool::new(false));
        let peak = Arc::new(AtomicU64::new(baseline.unwrap_or(0)));
        let thread = baseline.map(|_| {
            let (stop, peak) = (Arc::clone(&stop), Arc::clone(&peak));
            std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    if let Some(v) = vram_used() {
                        peak.fetch_max(v, Ordering::SeqCst);
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
            })
        });
        Self {
            stop,
            peak,
            baseline,
            thread,
        }
    }

    fn stop(mut self) -> (Option<u64>, Option<u64>) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        (
            self.baseline,
            self.baseline.map(|_| self.peak.load(Ordering::SeqCst)),
        )
    }
}

// ---------- report ----------

#[derive(Deserialize)]
struct Block {
    start: f64,
    end: f64,
    lang: String,
}

fn report(dir: &Path, reference: &str) -> Result<()> {
    let mut results: Vec<RunResult> = Vec::new();
    for e in std::fs::read_dir(dir)? {
        let p = e?.path();
        if p.extension().is_some_and(|x| x == "json") {
            results.push(
                serde_json::from_slice(&std::fs::read(&p)?)
                    .with_context(|| p.display().to_string())?,
            );
        }
    }
    results.sort_by(|a, b| (&a.audio, &a.label).cmp(&(&b.audio, &b.label)));
    println!("| audio | run | model | backend | mode | lang | load, s | time, s | RTF | VRAM, MiB | CER vs ref | punct./100 letters | ru→Cyr | en→Lat | chunk lang ok |");
    println!("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|");
    for r in &results {
        let audio = file_name(Path::new(&r.audio));
        let reference_run = reference
            .split(',')
            .find_map(|l| results.iter().find(|x| x.audio == r.audio && x.label == l));
        let cer = match reference_run {
            Some(x) if x.label != r.label => format!("{:.1}%", 100.0 * cer(&x.text, &r.text)),
            Some(_) => "ref".into(),
            None => "—".into(),
        };
        let blocks: Option<Vec<Block>> =
            std::fs::read(Path::new(&r.audio).with_extension("blocks.json"))
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok());
        let (ru_cyr, en_lat, chunk_ok) = match &blocks {
            Some(bl) => script_scores(r, bl),
            None => ("—".into(), "—".into(), "—".into()),
        };
        let vram = r
            .vram_peak_mib
            .zip(r.vram_baseline_mib)
            .map(|(p, b)| format!("+{}", p.saturating_sub(b)))
            .unwrap_or_else(|| "?".into());
        let lang = match (&r.lang[..], &r.detected) {
            ("auto", Some(d)) if r.mode == Mode::Full => format!("auto→{d}"),
            (l, _) => l.to_string(),
        };
        let beam = if r.beam > 1 {
            format!(" beam{}", r.beam)
        } else {
            String::new()
        };
        let prompt = if r.prompt { " +prompt" } else { "" };
        println!(
            "| {audio} | {} | {} | {}{beam}{prompt} | {:?} | {lang} | {:.1} | {:.1} | {:.3} | {vram} | {cer} | {:.1} | {ru_cyr} | {en_lat} | {chunk_ok} |",
            r.label,
            r.model.trim_start_matches("ggml-").trim_end_matches(".bin"),
            r.backend,
            r.mode,
            r.load_sec,
            r.wall_sec,
            r.rtf,
            punctuation(&r.text),
        );
    }
    Ok(())
}

/// Punctuation marks per 100 letters: ~4 for punctuated Russian or English prose, ~0 without.
fn punctuation(text: &str) -> f64 {
    let letters = text.chars().filter(|c| c.is_alphabetic()).count();
    let marks = text.chars().filter(|c| ".,!?;:".contains(*c)).count();
    100.0 * marks as f64 / letters.max(1) as f64
}

fn lang_at(blocks: &[Block], t: f64) -> Option<&str> {
    blocks
        .iter()
        .find(|b| t >= b.start && t < b.end)
        .map(|b| b.lang.as_str())
}

/// Share of letters in the expected script for ru and en stretches, and how many VAD chunks got
/// the language of the stretch holding most of them.
fn script_scores(r: &RunResult, blocks: &[Block]) -> (String, String, String) {
    let (mut ru_cyr, mut ru_all, mut en_lat, mut en_all) = (0usize, 0usize, 0usize, 0usize);
    for s in &r.segments {
        let mid = (s.start + s.end) / 2.0;
        let cyr = s
            .text
            .chars()
            .filter(|c| matches!(c, 'а'..='я' | 'А'..='Я' | 'ё' | 'Ё'))
            .count();
        let lat = s.text.chars().filter(|c| c.is_ascii_alphabetic()).count();
        match lang_at(blocks, mid) {
            Some("ru") => {
                ru_cyr += cyr;
                ru_all += cyr + lat;
            }
            Some("en") => {
                en_lat += lat;
                en_all += cyr + lat;
            }
            _ => {}
        }
    }
    let pct = |a: usize, b: usize| {
        if b == 0 {
            "—".to_string()
        } else {
            format!("{:.1}%", 100.0 * a as f64 / b as f64)
        }
    };
    let chunk_ok = if r.chunks.is_empty() || r.lang != "auto" {
        "—".to_string()
    } else {
        let ok = r
            .chunks
            .iter()
            .filter(|c| {
                let mut ru = 0.0;
                let mut en = 0.0;
                for b in blocks {
                    let overlap = (c.end.min(b.end) - c.start.max(b.start)).max(0.0);
                    if b.lang == "ru" {
                        ru += overlap
                    } else {
                        en += overlap
                    }
                }
                (if ru >= en { "ru" } else { "en" }) == c.lang
            })
            .count();
        format!("{ok}/{}", r.chunks.len())
    };
    (pct(ru_cyr, ru_all), pct(en_lat, en_all), chunk_ok)
}

/// Lowercase letters and digits only, words separated by one space.
fn normalize(s: &str) -> Vec<char> {
    let mut out = Vec::new();
    let mut space = true;
    for c in s.chars().flat_map(char::to_lowercase) {
        let c = if c == 'ё' { 'е' } else { c };
        if c.is_alphanumeric() {
            out.push(c);
            space = false;
        } else if !space {
            out.push(' ');
            space = true;
        }
    }
    while out.last() == Some(&' ') {
        out.pop();
    }
    out
}

/// Character error rate of `hyp` against `reference` (Levenshtein distance / reference length).
fn cer(reference: &str, hyp: &str) -> f64 {
    let a = normalize(reference);
    let b = normalize(hyp);
    if a.is_empty() {
        return if b.is_empty() { 0.0 } else { 1.0 };
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = (prev[j] + usize::from(ca != cb))
                .min(prev[j + 1] + 1)
                .min(cur[j] + 1);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()] as f64 / a.len() as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cer_counts_edits_on_normalised_text() {
        assert_eq!(cer("Привет, мир!", "привет мир"), 0.0);
        assert!((cer("abcd", "abxd") - 0.25).abs() < 1e-9);
        assert_eq!(cer("ёлка", "елка"), 0.0);
    }
}
