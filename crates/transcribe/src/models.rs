//! whisper models: which ones, where they live and how they get there.
//!
//! Models are downloaded from Hugging Face on first use into `~/.local/share/recsky/models`
//! (`$RECSKY_MODELS` overrides it). A download goes to `<file>.part`, resumes after an
//! interruption, and becomes the model only once its SHA-256 matches.

use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub id: &'static str,
    pub file: &'static str,
    pub url: &'static str,
    pub size: u64,
    pub sha256: &'static str,
    /// For the settings list.
    pub title: &'static str,
}

/// The default on a GPU: phase 0 measured 10 minutes of speech in 30 s on an RTX 3050 Ti.
pub const GPU_DEFAULT: &str = "large-v3-turbo-q5_0";
/// The default on the CPU: about a third of real time on 8 threads; turbo is slower than real time.
pub const CPU_DEFAULT: &str = "small";

pub const MODELS: &[ModelInfo] = &[
    ModelInfo {
        id: "large-v3-turbo-q5_0",
        file: "ggml-large-v3-turbo-q5_0.bin",
        url:
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin",
        size: 574_041_195,
        sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
        title: "large-v3-turbo q5_0 — лучший для GPU",
    },
    ModelInfo {
        id: "large-v3-turbo-q8_0",
        file: "ggml-large-v3-turbo-q8_0.bin",
        url:
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q8_0.bin",
        size: 874_188_075,
        sha256: "317eb69c11673c9de1e1f0d459b253999804ec71ac4c23c17ecf5fbe24e259a1",
        title: "large-v3-turbo q8_0 — то же, +290 МиБ видеопамяти",
    },
    ModelInfo {
        id: "medium-q5_0",
        file: "ggml-medium-q5_0.bin",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-medium-q5_0.bin",
        size: 539_212_467,
        sha256: "19fea4b380c3a618ec4723c3eef2eb785ffba0d0538cf43f8f235e7b3b34220f",
        title: "medium q5_0",
    },
    ModelInfo {
        id: "small",
        file: "ggml-small.bin",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.bin",
        size: 487_601_967,
        sha256: "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b",
        title: "small — лучший для CPU",
    },
];

/// Silero VAD for whisper.cpp: finds the speech to cut into chunks.
pub const VAD: ModelInfo = ModelInfo {
    id: "silero-v5.1.2",
    file: "ggml-silero-v5.1.2.bin",
    url: "https://huggingface.co/ggml-org/whisper-vad/resolve/main/ggml-silero-v5.1.2.bin",
    size: 885_098,
    sha256: "29940d98d42b91fbd05ce489f3ecf7c72f0a42f027e4875919a28fb4c04ea2cf",
    title: "Silero VAD",
};

pub fn find(id: &str) -> Option<&'static ModelInfo> {
    MODELS.iter().find(|m| m.id == id)
}

/// `$RECSKY_MODELS`, else `$XDG_DATA_HOME/recsky/models`, else `~/.local/share/recsky/models`.
pub fn models_dir() -> PathBuf {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty());
    if let Some(d) = var("RECSKY_MODELS") {
        return PathBuf::from(d);
    }
    let data = var("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(var("HOME").unwrap_or_default())
            .join(".local")
            .join("share")
    });
    data.join("recsky").join("models")
}

pub fn path(dir: &Path, m: &ModelInfo) -> PathBuf {
    dir.join(m.file)
}

/// The model is there with its full size (hashes are checked when downloading, not on every run).
pub fn is_present(dir: &Path, m: &ModelInfo) -> bool {
    fs::metadata(path(dir, m)).is_ok_and(|md| md.is_file() && md.len() == m.size)
}

#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error("download of {file} cancelled")]
    Cancelled { file: String },
    #[error("{file}: {message}")]
    Failed { file: String, message: String },
}

/// Downloads `m` into `dir` unless it is there. `progress(done, total)` is called as bytes arrive.
pub fn ensure(
    dir: &Path,
    m: &ModelInfo,
    progress: &mut dyn FnMut(u64, u64),
    cancel: &AtomicBool,
) -> Result<PathBuf, DownloadError> {
    if is_present(dir, m) {
        return Ok(path(dir, m));
    }
    download_from(dir, m, m.url, progress, cancel)
}

/// The download itself, from `url` (tests serve the file locally).
pub fn download_from(
    dir: &Path,
    m: &ModelInfo,
    url: &str,
    progress: &mut dyn FnMut(u64, u64),
    cancel: &AtomicBool,
) -> Result<PathBuf, DownloadError> {
    let fail = |message: String| DownloadError::Failed {
        file: m.file.to_string(),
        message,
    };
    let io_fail = |e: io::Error| fail(e.to_string());
    fs::create_dir_all(dir).map_err(io_fail)?;
    let part = dir.join(format!("{}.part", m.file));

    // Resume: hash what is already there and ask for the rest.
    let mut hasher = Sha256::new();
    let mut have = 0u64;
    if let Ok(mut f) = File::open(&part) {
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = f.read(&mut buf).map_err(io_fail)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            have += n as u64;
        }
    }
    if have > m.size {
        fs::remove_file(&part).map_err(io_fail)?;
        hasher = Sha256::new();
        have = 0;
    }

    let agent = agent();
    let mut req = agent.get(url);
    if have > 0 {
        req = req.header("Range", &format!("bytes={have}-"));
    }
    let resp = req.call().map_err(|e| fail(format!("GET {url}: {e}")))?;
    let resumed = resp.status().as_u16() == 206;
    if have > 0 && !resumed {
        // The server sent the whole file: start over.
        hasher = Sha256::new();
        have = 0;
    }
    let mut out = OpenOptions::new()
        .create(true)
        .write(true)
        .append(resumed)
        .truncate(!resumed)
        .open(&part)
        .map_err(io_fail)?;
    let mut body = resp.into_body();
    let mut reader = body.as_reader();
    let mut buf = vec![0u8; 1 << 16];
    let mut done = have;
    progress(done, m.size);
    let mut last_report = done;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(DownloadError::Cancelled {
                file: m.file.to_string(),
            });
        }
        let n = reader.read(&mut buf).map_err(io_fail)?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).map_err(io_fail)?;
        hasher.update(&buf[..n]);
        done += n as u64;
        if done > m.size {
            break;
        }
        if done - last_report >= 1 << 20 || done == m.size {
            progress(done, m.size);
            last_report = done;
        }
    }
    out.sync_all().map_err(io_fail)?;
    drop(out);
    let hash = hex(&hasher.finalize());
    if done != m.size || hash != m.sha256 {
        let _ = fs::remove_file(&part);
        return Err(fail(format!(
            "got {done} bytes with SHA-256 {hash}, expected {} bytes with {}",
            m.size, m.sha256
        )));
    }
    let dest = path(dir, m);
    fs::rename(&part, &dest).map_err(io_fail)?;
    progress(done, m.size);
    Ok(dest)
}

fn agent() -> ureq::Agent {
    // One process-wide TLS provider: ring (see the workspace Cargo.toml). rustls deprecates it
    // for lacking post-quantum key exchange; that does not matter for public model files whose
    // SHA-256 is checked anyway, and it spares the C build of aws-lc.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    ureq::Agent::config_builder()
        .timeout_connect(Some(std::time::Duration::from_secs(20)))
        .timeout_recv_body(None)
        .build()
        .into()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    #[test]
    fn catalog_is_consistent() {
        assert!(find(GPU_DEFAULT).is_some() && find(CPU_DEFAULT).is_some());
        for m in MODELS.iter().chain([&VAD]) {
            assert!(m.url.ends_with(m.file), "{}", m.id);
            assert_eq!(m.sha256.len(), 64);
        }
    }

    /// Serves `body` over plain HTTP; honours `Range: bytes=N-` when `ranges` is set.
    fn serve(body: Vec<u8>, ranges: bool, requests: usize) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/model.bin", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for _ in 0..requests {
                let (mut s, _) = l.accept().unwrap();
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut from = 0usize;
                loop {
                    let mut line = String::new();
                    r.read_line(&mut line).unwrap();
                    if line.trim().is_empty() {
                        break;
                    }
                    let lower = line.to_lowercase();
                    if let Some(v) = lower.strip_prefix("range: bytes=") {
                        if ranges {
                            from = v.trim().trim_end_matches('-').parse().unwrap();
                        }
                    }
                }
                let part = &body[from..];
                let status = if from > 0 {
                    "206 Partial Content"
                } else {
                    "200 OK"
                };
                write!(
                    s,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    part.len()
                )
                .unwrap();
                s.write_all(part).unwrap();
            }
        });
        url
    }

    fn fake(body: &[u8]) -> ModelInfo {
        let sha = hex(&Sha256::digest(body));
        ModelInfo {
            id: "fake",
            file: "ggml-fake.bin",
            url: "",
            size: body.len() as u64,
            sha256: Box::leak(sha.into_boxed_str()),
            title: "fake",
        }
    }

    #[test]
    fn downloads_verifies_and_resumes() {
        let body: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let m = fake(&body);
        let dir = tempfile::tempdir().unwrap();
        let no = AtomicBool::new(false);

        // Half a file left by an interrupted download: only the rest is fetched.
        fs::write(dir.path().join("ggml-fake.bin.part"), &body[..100_000]).unwrap();
        let url = serve(body.clone(), true, 1);
        let mut seen = Vec::new();
        let p = download_from(dir.path(), &m, &url, &mut |d, t| seen.push((d, t)), &no).unwrap();
        assert_eq!(fs::read(&p).unwrap(), body);
        assert_eq!(seen.first(), Some(&(100_000, 300_000)));
        assert_eq!(seen.last(), Some(&(300_000, 300_000)));
        assert!(is_present(dir.path(), &m));
        assert!(!dir.path().join("ggml-fake.bin.part").exists());

        // A server without ranges sends everything again; that works too.
        let dir2 = tempfile::tempdir().unwrap();
        fs::write(dir2.path().join("ggml-fake.bin.part"), &body[..5]).unwrap();
        let url = serve(body.clone(), false, 1);
        let p = download_from(dir2.path(), &m, &url, &mut |_, _| {}, &no).unwrap();
        assert_eq!(fs::read(p).unwrap(), body);
    }

    #[test]
    fn a_wrong_hash_is_not_kept() {
        let body = vec![7u8; 1000];
        let mut m = fake(&body);
        m.sha256 = "0000000000000000000000000000000000000000000000000000000000000000";
        let dir = tempfile::tempdir().unwrap();
        let url = serve(body, true, 1);
        let e = download_from(
            dir.path(),
            &m,
            &url,
            &mut |_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap_err();
        assert!(e.to_string().contains("expected 1000 bytes"), "{e}");
        assert!(!is_present(dir.path(), &m));
        assert!(!dir.path().join("ggml-fake.bin.part").exists());
    }
}
