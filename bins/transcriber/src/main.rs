//! `recsky-transcriber`: whisper.cpp in a process of its own (see `recsky_transcribe::protocol`).
//!
//! - `recsky-transcriber probe` prints the GPUs whisper.cpp can use, as JSON.
//! - `recsky-transcriber run` reads one job as JSON on stdin and writes events, one JSON object
//!   per line, on stdout. whisper.cpp and ggml log on stderr.
//!
//! Each track is read in windows of 5 minutes, converted to 16 kHz mono, cut by Silero VAD into
//! chunks of at most 30 s at pauses, and every chunk is transcribed in its own language (Russian
//! or English, detected per chunk unless the job fixes one) with a punctuated prompt in that
//! language. Phase 0 measured all of this: `docs/plan.md`, «Спайк whisper.cpp».
//!
//! A chunk where the language switches gets an unsure detection; it is split at its pauses, each
//! phrase gets its own language, and the parts are transcribed separately. Otherwise the small
//! model drops the English half of a Russian chunk entirely.

use anyhow::{bail, Context, Result};
use recsky_recorder::wav::WavReader;
use recsky_transcribe::audio::{To16kMono, RATE};
use recsky_transcribe::chunks::{
    merge_speech, plan_window, regroup, spans_within, MIXED_LANGUAGE_P,
};
use recsky_transcribe::protocol::{Event, Gpu, Job, JobTrack, Language, Probe, Segment};
use std::ffi::CStr;
use std::io::{Read, Write};
use std::path::Path;
use std::time::Instant;
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState,
    WhisperVadContext, WhisperVadContextParams, WhisperVadParams,
};

const WINDOW_SEC: f64 = 300.0;
const MAX_CHUNK_SEC: f64 = 30.0;
/// Samples kept at the end of a window without speech, in case speech starts at the edge.
const TAIL_SEC: f64 = 2.0;
/// Read this much of the WAV at a time.
const READ_SEC: usize = 10;
/// Speech spans shorter than this are too short to tell the language of; they take a neighbour's.
const DETECT_MIN_SEC: f64 = 1.5;

fn main() {
    quiet_debug_logs();
    let result = match std::env::args().nth(1).as_deref() {
        Some("probe") => probe(),
        Some("run") => run(),
        _ => {
            eprintln!("usage: recsky-transcriber probe | recsky-transcriber run < job.json");
            std::process::exit(2);
        }
    };
    if let Err(e) = result {
        emit(&Event::Error {
            message: format!("{e:#}"),
        });
        eprintln!("recsky-transcriber: {e:#}");
        std::process::exit(1);
    }
}

/// whisper.cpp logs every decoded token at debug level: megabytes per hour of audio. Everything
/// from info up still goes to stderr, which the app keeps as `.transcriber.log`.
fn quiet_debug_logs() {
    use std::os::raw::{c_char, c_void};
    use std::sync::atomic::{AtomicU32, Ordering};
    use whisper_rs_sys::{
        ggml_log_level, ggml_log_level_GGML_LOG_LEVEL_CONT as CONT,
        ggml_log_level_GGML_LOG_LEVEL_DEBUG as DEBUG, ggml_log_set, whisper_log_set,
    };
    static LAST: AtomicU32 = AtomicU32::new(0);
    unsafe extern "C" fn filter(level: ggml_log_level, text: *const c_char, _: *mut c_void) {
        // A continuation belongs to the level of the line it continues.
        let level = if level == CONT {
            LAST.load(Ordering::Relaxed)
        } else {
            LAST.store(level, Ordering::Relaxed);
            level
        };
        if level == DEBUG || text.is_null() {
            return;
        }
        // SAFETY: ggml passes a NUL-terminated string valid for the call.
        let bytes = unsafe { CStr::from_ptr(text) }.to_bytes();
        let _ = std::io::stderr().write_all(bytes);
    }
    // SAFETY: the callback is a plain function that lives for the whole process.
    unsafe {
        whisper_log_set(Some(filter), std::ptr::null_mut());
        ggml_log_set(Some(filter), std::ptr::null_mut());
    }
}

/// One event on stdout. Nobody reading any more means the job is gone: stop working for it.
fn emit(e: &Event) {
    let mut out = std::io::stdout().lock();
    let ok = serde_json::to_writer(&mut out, e).is_ok()
        && out.write_all(b"\n").is_ok()
        && out.flush().is_ok();
    if !ok {
        eprintln!("recsky-transcriber: stdout closed, stopping");
        std::process::exit(3);
    }
}

fn probe() -> Result<()> {
    let gpus = gpus();
    let p = Probe {
        whisper: whisper_rs::get_whisper_version().to_string(),
        gpu_build: cfg!(feature = "vulkan"),
        preferred_gpu: preferred(&gpus),
        gpus,
    };
    println!("{}", serde_json::to_string(&p)?);
    Ok(())
}

/// GPUs in the order whisper.cpp counts them for `gpu_device`: every GPU and integrated GPU in
/// ggml's registry. Vulkan lists them in driver order, which here puts the integrated AMD first.
fn gpus() -> Vec<Gpu> {
    use whisper_rs_sys::{
        ggml_backend_dev_count, ggml_backend_dev_description, ggml_backend_dev_get,
        ggml_backend_dev_memory, ggml_backend_dev_type,
        ggml_backend_dev_type_GGML_BACKEND_DEVICE_TYPE_GPU as GPU,
        ggml_backend_dev_type_GGML_BACKEND_DEVICE_TYPE_IGPU as IGPU,
    };
    let mut out = Vec::new();
    // SAFETY: ggml's device registry is static; the pointers it returns live as long as the
    // process, and the description is a NUL-terminated string.
    unsafe {
        for i in 0..ggml_backend_dev_count() {
            let dev = ggml_backend_dev_get(i);
            let kind = ggml_backend_dev_type(dev);
            if kind != GPU && kind != IGPU {
                continue;
            }
            let desc = ggml_backend_dev_description(dev);
            let name = if desc.is_null() {
                format!("GPU {}", out.len())
            } else {
                CStr::from_ptr(desc).to_string_lossy().into_owned()
            };
            let (mut free, mut total) = (0usize, 0usize);
            ggml_backend_dev_memory(dev, &mut free, &mut total);
            out.push(Gpu {
                index: out.len() as i32,
                name,
                integrated: kind == IGPU,
                free_mib: (free >> 20) as u64,
                total_mib: (total >> 20) as u64,
            });
        }
    }
    out
}

/// The first discrete GPU. Integrated ones are left out: on this machine the AMD iGPU was
/// slower than the CPU.
fn preferred(gpus: &[Gpu]) -> Option<i32> {
    gpus.iter().find(|g| !g.integrated).map(|g| g.index)
}

fn path_str(p: &Path) -> Result<&str> {
    p.to_str()
        .with_context(|| format!("not UTF-8: {}", p.display()))
}

/// Punctuated openers: whisper goes on in the style of its prompt. Without one,
/// large-v3-turbo writes English with no punctuation at all (phase 0).
fn prompt_for(lang: &str) -> &'static str {
    match lang {
        "ru" => "Здравствуйте. Это запись разговора, давайте начнём.",
        _ => "Hello, everyone. This is a recording of our call, so let's begin.",
    }
}

/// Decoding parameters for one language. Built once per language and cloned per chunk:
/// `set_initial_prompt` leaks its string in whisper-rs 0.16, a clone shares it.
fn params(lang: &'static str, threads: i32) -> FullParams<'static, 'static> {
    let mut p = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    p.set_n_threads(threads);
    p.set_translate(false);
    p.set_language(Some(lang));
    p.set_initial_prompt(prompt_for(lang));
    p.set_print_progress(false);
    p.set_print_realtime(false);
    p.set_print_special(false);
    p.set_print_timestamps(false);
    p
}

struct Whisper {
    state: WhisperState,
    vad: WhisperVadContext,
    ru: FullParams<'static, 'static>,
    en: FullParams<'static, 'static>,
    language: Language,
    threads: i32,
}

fn run() -> Result<()> {
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .context("read the job from stdin")?;
    let job: Job = serde_json::from_str(&input).context("the job on stdin")?;
    let threads = job.threads.unwrap_or_else(|| {
        std::thread::available_parallelism()
            .map(|n| n.get().min(8) as i32)
            .unwrap_or(4)
    });

    let (gpu_index, device) = if job.gpu {
        let gpus = gpus();
        let index = job
            .gpu_device
            .or_else(|| preferred(&gpus))
            .context("no discrete GPU for this job")?;
        let Some(g) = gpus.iter().find(|g| g.index == index) else {
            bail!("no GPU {index}; this build sees {}", gpus.len());
        };
        (index, g.name.clone())
    } else {
        (0, "cpu".to_string())
    };

    let t = Instant::now();
    let mut cp = WhisperContextParameters::default();
    cp.use_gpu(job.gpu).gpu_device(gpu_index).flash_attn(true);
    let ctx = WhisperContext::new_with_params(path_str(&job.model)?, cp)
        .with_context(|| format!("load {}", job.model.display()))?;
    let state = ctx.create_state().context("create the whisper state")?;
    let mut vcp = WhisperVadContextParams::new();
    vcp.set_n_threads(threads);
    vcp.set_use_gpu(false);
    let vad = WhisperVadContext::new(path_str(&job.vad_model)?, vcp)
        .with_context(|| format!("load {}", job.vad_model.display()))?;
    emit(&Event::Ready {
        backend: if job.gpu { "vulkan" } else { "cpu" }.into(),
        device,
        model: job
            .model
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        whisper: whisper_rs::get_whisper_version().to_string(),
        load_sec: t.elapsed().as_secs_f64(),
    });

    let mut w = Whisper {
        state,
        vad,
        ru: params("ru", threads),
        en: params("en", threads),
        language: job.language,
        threads,
    };
    for track in &job.tracks {
        w.track(track)
            .with_context(|| format!("{}", track.path.display()))?;
    }
    emit(&Event::Done);
    Ok(())
}

impl Whisper {
    fn track(&mut self, t: &JobTrack) -> Result<()> {
        let mut reader = WavReader::open(&t.path)?;
        let info = reader.info();
        let rate = info.spec.rate;
        emit(&Event::Track {
            file: t.file.clone(),
            duration_sec: info.frames as f64 / rate as f64,
        });
        let start_frame = (t.start_sec.max(0.0) * rate as f64) as u64;
        reader.seek(start_frame);
        let mut conv = To16kMono::new(rate, info.spec.channels);
        let secs = |n: usize| n as f64 / RATE as f64;
        let samples = |s: f64| (s * RATE as f64) as usize;
        let window = samples(WINDOW_SEC);
        let mut buf: Vec<f32> = Vec::with_capacity(window + samples(60.0));
        // The track time of buf[0].
        let mut t0 = reader.position() as f64 / rate as f64;
        let mut raw = Vec::new();
        let mut eof = false;
        loop {
            while buf.len() < window && !eof {
                if reader.read(rate as usize * READ_SEC, &mut raw)? == 0 {
                    conv.finish(&mut buf);
                    eof = true;
                } else {
                    conv.push(&raw, &mut buf);
                }
            }
            let spans = self.speech(&buf)?;
            let chunks = merge_speech(&spans, samples(MAX_CHUNK_SEC));
            let mut plan = plan_window(&chunks, buf.len(), eof, samples(TAIL_SEC));
            if plan.keep_from == 0 && !eof && buf.len() >= window {
                // Cannot happen with 30 s chunks in a 5 min window; never loop forever anyway.
                plan.commit = chunks.len();
                plan.keep_from = buf.len();
            }
            for &(a, b) in &chunks[..plan.commit] {
                self.chunk(&t.file, &buf, &spans_within(&spans, a, b), (a, b), t0)?;
            }
            emit(&Event::Progress {
                file: t.file.clone(),
                sec: t0 + secs(plan.keep_from),
            });
            if eof {
                break;
            }
            buf.drain(..plan.keep_from);
            t0 += secs(plan.keep_from);
        }
        emit(&Event::TrackDone {
            file: t.file.clone(),
        });
        Ok(())
    }

    /// Speech in `pcm` as sample ranges (Silero VAD: pauses from 300 ms, 200 ms of padding).
    fn speech(&mut self, pcm: &[f32]) -> Result<Vec<(usize, usize)>> {
        if pcm.is_empty() {
            return Ok(Vec::new());
        }
        let mut vp = WhisperVadParams::new();
        vp.set_min_silence_duration(300);
        vp.set_speech_pad(200);
        let to_sample = |cs: f32| (((cs as f64) / 100.0 * RATE as f64) as usize).min(pcm.len());
        Ok(self
            .vad
            .segments_from_samples(vp, pcm)
            .context("VAD")?
            .map(|s| (to_sample(s.start), to_sample(s.end)))
            .filter(|(a, b)| b > a)
            .collect())
    }

    /// Transcribes `buf[a..b]` (speech `spans` inside it), in parts when it mixes languages.
    /// `t0` is the track time of `buf[0]`.
    fn chunk(
        &mut self,
        file: &str,
        buf: &[f32],
        spans: &[(usize, usize)],
        (a, b): (usize, usize),
        t0: f64,
    ) -> Result<()> {
        let at = |n: usize| t0 + n as f64 / RATE as f64;
        if let Some(lang) = self.language.code() {
            return self.transcribe(file, &buf[a..b], lang, None, (at(a), at(b)));
        }
        let (lang, ru, en) = self.detect(&buf[a..b])?;
        if ru.min(en) <= MIXED_LANGUAGE_P || spans.len() < 2 {
            return self.transcribe(file, &buf[a..b], lang, Some((ru, en)), (at(a), at(b)));
        }
        let min = (DETECT_MIN_SEC * RATE as f64) as usize;
        let mut langs = Vec::with_capacity(spans.len());
        let mut probs = Vec::with_capacity(spans.len());
        for &(s, e) in spans {
            if e - s >= min {
                let (l, r, n) = self.detect(&buf[s..e])?;
                langs.push(Some(l));
                probs.push(Some((r, n)));
            } else {
                langs.push(None);
                probs.push(None);
            }
        }
        let max = (MAX_CHUNK_SEC * RATE as f64) as usize;
        for (s, e, l) in regroup(spans, &langs, lang, max) {
            // The probabilities of the first detected span in the part, for the record.
            let p = spans
                .iter()
                .zip(&probs)
                .find(|((x, _), p)| *x >= s && *x < e && p.is_some())
                .and_then(|(_, p)| *p);
            self.transcribe(file, &buf[s..e], l, p, (at(s), at(e)))?;
        }
        Ok(())
    }

    fn transcribe(
        &mut self,
        file: &str,
        pcm: &[f32],
        lang: &'static str,
        probs: Option<(f32, f32)>,
        (start, end): (f64, f64),
    ) -> Result<()> {
        let params = if lang == "ru" { &self.ru } else { &self.en };
        let t = Instant::now();
        self.state.full(params.clone(), pcm).context("transcribe")?;
        eprintln!(
            "recsky-transcriber: {file} {start:.1}-{end:.1} s in {lang}: {:.2} s",
            t.elapsed().as_secs_f64()
        );
        let mut segments = Vec::new();
        for seg in self.state.as_iter() {
            let text = seg.to_str_lossy()?.into_owned();
            if text.trim().is_empty() {
                continue;
            }
            segments.push(Segment {
                start: start + seg.start_timestamp() as f64 / 100.0,
                end: (start + seg.end_timestamp() as f64 / 100.0).min(end.max(start)),
                text,
            });
        }
        emit(&Event::Chunk {
            file: file.to_string(),
            start,
            end,
            lang: lang.to_string(),
            p_ru: probs.map(|p| p.0),
            p_en: probs.map(|p| p.1),
            segments,
        });
        Ok(())
    }

    /// Russian or English, whichever whisper finds more likely: Ukrainian or Bulgarian guesses
    /// on Russian speech must not win.
    fn detect(&mut self, pcm: &[f32]) -> Result<(&'static str, f32, f32)> {
        let t = Instant::now();
        self.state
            .pcm_to_mel(pcm, self.threads as usize)
            .context("mel for language detection")?;
        let (_, probs) = self
            .state
            .lang_detect(0, self.threads as usize)
            .context("detect the language")?;
        let ru = whisper_rs::get_lang_id("ru").context("ru id")? as usize;
        let en = whisper_rs::get_lang_id("en").context("en id")? as usize;
        let (pr, pe) = (probs[ru], probs[en]);
        eprintln!(
            "recsky-transcriber: detect {:.1} s of audio: ru {pr:.3} en {pe:.3} in {:.2} s",
            pcm.len() as f64 / RATE as f64,
            t.elapsed().as_secs_f64()
        );
        Ok((if pr >= pe { "ru" } else { "en" }, pr, pe))
    }
}
