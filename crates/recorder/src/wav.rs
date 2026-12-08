//! A crash-tolerant 16-bit PCM WAV writer.
//!
//! The header is a fixed 80 bytes: `RIFF`, a 28-byte `JUNK` chunk reserved for RF64's `ds64`,
//! `fmt `, then `data`. Samples are appended as they come; every `sync_every` the sizes in the
//! header are rewritten and the file is flushed to disk with `fdatasync`. A crash therefore loses
//! at most `sync_every` of audio, and [`repair`] rebuilds the header from the file length.
//! Past 4 GiB the header turns into RF64 (EBU Tech 3306), which ffmpeg and whisper loaders read.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::time::{Duration, Instant};

pub const HEADER_LEN: u64 = 80;
/// Largest data size a plain RIFF header can describe: the RIFF size field covers
/// 72 bytes of header after it plus the data.
pub const RIFF_MAX_DATA: u64 = u32::MAX as u64 - (HEADER_LEN - 8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WavSpec {
    pub rate: u32,
    pub channels: u16,
}

impl WavSpec {
    pub fn block_align(&self) -> u64 {
        self.channels as u64 * 2
    }
    pub fn frames_to_secs(&self, frames: u64) -> f64 {
        frames as f64 / self.rate as f64
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WavInfo {
    pub spec: WavSpec,
    pub frames: u64,
    pub rf64: bool,
}

pub struct WavWriter {
    file: File,
    spec: WavSpec,
    data_bytes: u64,
    sync_every: Duration,
    last_sync: Instant,
    rf64_threshold: u64,
    rf64: bool,
    buf: Vec<u8>,
}

impl WavWriter {
    /// Creates the file and makes its empty header durable.
    pub fn create(path: &Path, spec: WavSpec, sync_every: Duration) -> io::Result<Self> {
        Self::with_rf64_threshold(path, spec, sync_every, RIFF_MAX_DATA)
    }

    /// Like [`create`](Self::create) with a lower RF64 switch point, so tests need not write 4 GiB.
    #[doc(hidden)]
    pub fn with_rf64_threshold(
        path: &Path,
        spec: WavSpec,
        sync_every: Duration,
        rf64_threshold: u64,
    ) -> io::Result<Self> {
        let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
        file.write_all(&header(spec, 0, false))?;
        file.sync_all()?;
        if let Some(dir) = path.parent() {
            sync_dir(dir)?;
        }
        Ok(Self {
            file,
            spec,
            data_bytes: 0,
            sync_every,
            last_sync: Instant::now(),
            rf64_threshold: rf64_threshold.min(RIFF_MAX_DATA),
            rf64: false,
            buf: Vec::new(),
        })
    }

    pub fn spec(&self) -> WavSpec {
        self.spec
    }

    pub fn frames(&self) -> u64 {
        self.data_bytes / self.spec.block_align()
    }

    pub fn is_rf64(&self) -> bool {
        self.rf64
    }

    /// Appends interleaved samples (a whole number of frames).
    pub fn write_samples(&mut self, samples: &[i16]) -> io::Result<()> {
        debug_assert_eq!(samples.len() % self.spec.channels as usize, 0);
        self.buf.clear();
        self.buf.reserve(samples.len() * 2);
        for s in samples {
            self.buf.extend_from_slice(&s.to_le_bytes());
        }
        self.file.write_all(&self.buf)?;
        self.data_bytes += self.buf.len() as u64;
        self.maybe_sync()
    }

    /// Appends `frames` frames of silence.
    pub fn write_silence(&mut self, frames: u64) -> io::Result<()> {
        let chunk = vec![0i16; (self.spec.rate as usize / 10).max(1) * self.spec.channels as usize];
        let per_chunk = (chunk.len() / self.spec.channels as usize) as u64;
        let mut left = frames;
        while left > 0 {
            let n = left.min(per_chunk);
            self.write_samples(&chunk[..n as usize * self.spec.channels as usize])?;
            left -= n;
        }
        Ok(())
    }

    fn maybe_sync(&mut self) -> io::Result<()> {
        if !self.rf64 && self.data_bytes > self.rf64_threshold {
            self.rf64 = true;
            self.sync()?;
        } else if self.last_sync.elapsed() >= self.sync_every {
            self.sync()?;
        }
        Ok(())
    }

    /// Rewrites the header for the data written so far and flushes everything to disk.
    pub fn sync(&mut self) -> io::Result<()> {
        self.file
            .write_all_at(&header(self.spec, self.data_bytes, self.rf64), 0)?;
        self.file.sync_data()?;
        self.last_sync = Instant::now();
        Ok(())
    }

    pub fn finish(mut self) -> io::Result<WavInfo> {
        self.sync()?;
        Ok(WavInfo {
            spec: self.spec,
            frames: self.frames(),
            rf64: self.rf64,
        })
    }
}

/// The 80-byte header for `data_bytes` of samples.
pub fn header(spec: WavSpec, data_bytes: u64, rf64: bool) -> [u8; HEADER_LEN as usize] {
    let mut h = [0u8; HEADER_LEN as usize];
    let riff_size = HEADER_LEN - 8 + data_bytes;
    let block_align = spec.block_align() as u16;
    if rf64 {
        h[0..4].copy_from_slice(b"RF64");
        h[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    } else {
        h[0..4].copy_from_slice(b"RIFF");
        h[4..8].copy_from_slice(&(riff_size as u32).to_le_bytes());
    }
    h[8..12].copy_from_slice(b"WAVE");
    if rf64 {
        h[12..16].copy_from_slice(b"ds64");
        h[16..20].copy_from_slice(&28u32.to_le_bytes());
        h[20..28].copy_from_slice(&riff_size.to_le_bytes());
        h[28..36].copy_from_slice(&data_bytes.to_le_bytes());
        h[36..44].copy_from_slice(&(data_bytes / block_align as u64).to_le_bytes());
        // 44..48: table length 0
    } else {
        h[12..16].copy_from_slice(b"JUNK");
        h[16..20].copy_from_slice(&28u32.to_le_bytes());
    }
    h[48..52].copy_from_slice(b"fmt ");
    h[52..56].copy_from_slice(&16u32.to_le_bytes());
    h[56..58].copy_from_slice(&1u16.to_le_bytes()); // PCM
    h[58..60].copy_from_slice(&spec.channels.to_le_bytes());
    h[60..64].copy_from_slice(&spec.rate.to_le_bytes());
    h[64..68].copy_from_slice(&(spec.rate * block_align as u32).to_le_bytes());
    h[68..70].copy_from_slice(&block_align.to_le_bytes());
    h[70..72].copy_from_slice(&16u16.to_le_bytes());
    h[72..76].copy_from_slice(b"data");
    let data_field = if rf64 { u32::MAX } else { data_bytes as u32 };
    h[76..80].copy_from_slice(&data_field.to_le_bytes());
    h
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

/// Reads the spec and sizes from a header this module wrote.
pub fn read_info(path: &Path) -> io::Result<WavInfo> {
    let mut h = [0u8; HEADER_LEN as usize];
    File::open(path)?.read_exact(&mut h)?;
    let spec = parse_spec(&h)?;
    let rf64 = &h[0..4] == b"RF64";
    let data_bytes = if rf64 {
        u64::from_le_bytes(h[28..36].try_into().unwrap())
    } else {
        u32::from_le_bytes(h[76..80].try_into().unwrap()) as u64
    };
    Ok(WavInfo {
        spec,
        frames: data_bytes / spec.block_align(),
        rf64,
    })
}

fn parse_spec(h: &[u8; HEADER_LEN as usize]) -> io::Result<WavSpec> {
    if !(&h[0..4] == b"RIFF" || &h[0..4] == b"RF64") || &h[8..12] != b"WAVE" {
        return Err(bad("not a WAV file"));
    }
    if &h[48..52] != b"fmt " || &h[72..76] != b"data" {
        return Err(bad("not a recSky WAV layout (fmt at 48, data at 72)"));
    }
    let format = u16::from_le_bytes([h[56], h[57]]);
    let bits = u16::from_le_bytes([h[70], h[71]]);
    if format != 1 || bits != 16 {
        return Err(bad("only 16-bit PCM is supported"));
    }
    let channels = u16::from_le_bytes([h[58], h[59]]);
    let rate = u32::from_le_bytes(h[60..64].try_into().unwrap());
    if channels == 0 || rate == 0 {
        return Err(bad("zero channels or rate"));
    }
    Ok(WavSpec { rate, channels })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RepairReport {
    /// Frames the header described before the repair.
    pub frames_before: u64,
    pub info: WavInfo,
    /// Bytes of a partial frame cut from the end.
    pub truncated_bytes: u64,
}

/// Rebuilds the header from the file length, after a crash or a power loss.
pub fn repair(path: &Path) -> io::Result<RepairReport> {
    let before = read_info(path)?;
    let file = OpenOptions::new().read(true).write(true).open(path)?;
    let len = file.metadata()?.len();
    let data = len.saturating_sub(HEADER_LEN);
    let align = before.spec.block_align();
    let whole = data / align * align;
    let truncated = data - whole;
    if truncated > 0 {
        file.set_len(HEADER_LEN + whole)?;
    }
    let rf64 = whole > RIFF_MAX_DATA;
    file.write_all_at(&header(before.spec, whole, rf64), 0)?;
    file.sync_all()?;
    Ok(RepairReport {
        frames_before: before.frames,
        info: WavInfo {
            spec: before.spec,
            frames: whole / align,
            rf64,
        },
        truncated_bytes: truncated,
    })
}

/// Reads 16-bit PCM samples in order, from any frame on: the files this module writes and plain
/// RIFF WAVs from other tools (any chunk layout).
pub struct WavReader {
    file: File,
    info: WavInfo,
    data_offset: u64,
    /// The next frame to read.
    pos: u64,
}

impl WavReader {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let (info, data_offset) = match read_info(path) {
            Ok(info) => (info, HEADER_LEN),
            Err(_) => scan_chunks(&file)?,
        };
        Ok(Self {
            file,
            info,
            data_offset,
            pos: 0,
        })
    }

    pub fn info(&self) -> WavInfo {
        self.info
    }

    /// The next frame to read.
    pub fn position(&self) -> u64 {
        self.pos
    }

    /// Moves to `frame`, clamped to the end.
    pub fn seek(&mut self, frame: u64) {
        self.pos = frame.min(self.info.frames);
    }

    /// Reads up to `frames` frames of interleaved samples into `out` (replacing its contents) and
    /// returns how many frames came; 0 at the end.
    pub fn read(&mut self, frames: usize, out: &mut Vec<i16>) -> io::Result<usize> {
        let n = (frames as u64).min(self.info.frames - self.pos) as usize;
        let align = self.info.spec.block_align() as usize;
        let mut bytes = vec![0u8; n * align];
        self.file
            .read_exact_at(&mut bytes, self.data_offset + self.pos * align as u64)?;
        out.clear();
        out.extend(
            bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&b| i16::from_le_bytes(b)),
        );
        self.pos += n as u64;
        Ok(n)
    }
}

/// Walks the chunks of a RIFF WAV for `fmt ` and `data`: the spec and where the samples start.
fn scan_chunks(file: &File) -> io::Result<(WavInfo, u64)> {
    let len = file.metadata()?.len();
    let mut head = [0u8; 12];
    file.read_exact_at(&mut head, 0)?;
    if &head[0..4] != b"RIFF" || &head[8..12] != b"WAVE" {
        return Err(bad("not a WAV file"));
    }
    let mut at = 12u64;
    let mut spec = None;
    while at + 8 <= len {
        let mut ch = [0u8; 8];
        file.read_exact_at(&mut ch, at)?;
        let size = u32::from_le_bytes(ch[4..8].try_into().unwrap()) as u64;
        let body = at + 8;
        match &ch[0..4] {
            b"fmt " => {
                let mut f = [0u8; 16];
                file.read_exact_at(&mut f, body)?;
                let format = u16::from_le_bytes([f[0], f[1]]);
                let channels = u16::from_le_bytes([f[2], f[3]]);
                let rate = u32::from_le_bytes(f[4..8].try_into().unwrap());
                let bits = u16::from_le_bytes([f[14], f[15]]);
                // 0xFFFE is WAVE_FORMAT_EXTENSIBLE; ffmpeg writes it for some layouts.
                if !(format == 1 || format == 0xFFFE) || bits != 16 || channels == 0 || rate == 0 {
                    return Err(bad("only 16-bit PCM is supported"));
                }
                spec = Some(WavSpec { rate, channels });
            }
            b"data" => {
                let spec = spec.ok_or_else(|| bad("data before fmt"))?;
                // A size of 0 or past the end (streams, crashes): take what the file holds.
                let avail = len - body;
                let data = if size == 0 || size > avail {
                    avail
                } else {
                    size
                };
                let info = WavInfo {
                    spec,
                    frames: data / spec.block_align(),
                    rf64: false,
                };
                return Ok((info, body));
            }
            _ => {}
        }
        at = body + size + (size & 1);
    }
    Err(bad("no data chunk"))
}

pub(crate) fn sync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC: WavSpec = WavSpec {
        rate: 48_000,
        channels: 2,
    };

    fn samples(frames: usize) -> Vec<i16> {
        (0..frames * 2).map(|i| (i % 1000) as i16 - 500).collect()
    }

    #[test]
    fn header_matches_a_canonical_riff() {
        let h = header(SPEC, 19_200, false);
        assert_eq!(&h[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(h[4..8].try_into().unwrap()), 72 + 19_200);
        assert_eq!(&h[12..16], b"JUNK");
        assert_eq!(u32::from_le_bytes(h[64..68].try_into().unwrap()), 192_000);
        assert_eq!(u16::from_le_bytes([h[68], h[69]]), 4);
        assert_eq!(u32::from_le_bytes(h[76..80].try_into().unwrap()), 19_200);
    }

    #[test]
    fn reader_reads_from_any_frame() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.wav");
        let mut w = WavWriter::create(&p, SPEC, Duration::from_secs(2)).unwrap();
        let all = samples(1000);
        w.write_samples(&all).unwrap();
        w.finish().unwrap();
        let mut r = WavReader::open(&p).unwrap();
        assert_eq!(r.info().frames, 1000);
        let mut buf = Vec::new();
        assert_eq!(r.read(300, &mut buf).unwrap(), 300);
        assert_eq!(buf, all[..600]);
        r.seek(900);
        assert_eq!(r.read(300, &mut buf).unwrap(), 100);
        assert_eq!(buf, all[1800..]);
        assert_eq!(r.read(300, &mut buf).unwrap(), 0);
        assert!(buf.is_empty());
    }

    #[test]
    fn reader_reads_a_plain_wav() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("plain.wav");
        let pcm: Vec<i16> = (0..100).collect();
        let mut f = Vec::new();
        f.extend_from_slice(b"RIFF");
        f.extend_from_slice(&(4 + 8 + 16 + 8 + 4 + 8 + 200u32).to_le_bytes());
        f.extend_from_slice(b"WAVEfmt ");
        f.extend_from_slice(&16u32.to_le_bytes());
        f.extend_from_slice(&1u16.to_le_bytes());
        f.extend_from_slice(&1u16.to_le_bytes());
        f.extend_from_slice(&16_000u32.to_le_bytes());
        f.extend_from_slice(&32_000u32.to_le_bytes());
        f.extend_from_slice(&2u16.to_le_bytes());
        f.extend_from_slice(&16u16.to_le_bytes());
        f.extend_from_slice(b"LIST");
        f.extend_from_slice(&3u32.to_le_bytes());
        f.extend_from_slice(b"abc\0"); // odd size + pad byte
        f.extend_from_slice(b"data");
        f.extend_from_slice(&200u32.to_le_bytes());
        for s in &pcm {
            f.extend_from_slice(&s.to_le_bytes());
        }
        std::fs::write(&p, f).unwrap();
        let mut r = WavReader::open(&p).unwrap();
        assert_eq!(
            r.info().spec,
            WavSpec {
                rate: 16_000,
                channels: 1
            }
        );
        assert_eq!(r.info().frames, 100);
        let mut buf = Vec::new();
        r.seek(90);
        r.read(50, &mut buf).unwrap();
        assert_eq!(buf, pcm[90..]);
    }

    #[test]
    fn writes_and_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.wav");
        let mut w = WavWriter::create(&p, SPEC, Duration::from_secs(2)).unwrap();
        w.write_samples(&samples(4800)).unwrap();
        w.write_silence(2400).unwrap();
        let info = w.finish().unwrap();
        assert_eq!(info.frames, 7200);
        assert_eq!(read_info(&p).unwrap(), info);
        assert_eq!(std::fs::metadata(&p).unwrap().len(), HEADER_LEN + 7200 * 4);
    }

    #[test]
    fn refuses_to_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.wav");
        WavWriter::create(&p, SPEC, Duration::from_secs(2)).unwrap();
        assert!(WavWriter::create(&p, SPEC, Duration::from_secs(2)).is_err());
    }

    #[test]
    fn repair_restores_unsynced_data_and_cuts_a_partial_frame() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.wav");
        let mut w = WavWriter::create(&p, SPEC, Duration::from_secs(3600)).unwrap();
        w.write_samples(&samples(48_000)).unwrap();
        // Simulate a crash: the header still says 0 frames, plus 3 stray bytes.
        std::mem::forget(w);
        let f = OpenOptions::new().append(true).open(&p).unwrap();
        (&f).write_all(&[1, 2, 3]).unwrap();
        assert_eq!(read_info(&p).unwrap().frames, 0);

        let r = repair(&p).unwrap();
        assert_eq!(r.frames_before, 0);
        assert_eq!(r.info.frames, 48_000);
        assert_eq!(r.truncated_bytes, 3);
        assert_eq!(read_info(&p).unwrap().frames, 48_000);
        assert_eq!(
            std::fs::metadata(&p).unwrap().len(),
            HEADER_LEN + 48_000 * 4
        );
    }

    #[test]
    fn switches_to_rf64_past_the_threshold() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("big.wav");
        let mut w =
            WavWriter::with_rf64_threshold(&p, SPEC, Duration::from_secs(3600), 4 * 1000).unwrap();
        w.write_samples(&samples(900)).unwrap();
        assert!(!w.is_rf64());
        w.write_samples(&samples(200)).unwrap();
        assert!(w.is_rf64());
        let info = w.finish().unwrap();
        assert!(info.rf64);
        let mut h = [0u8; HEADER_LEN as usize];
        File::open(&p).unwrap().read_exact(&mut h).unwrap();
        assert_eq!(&h[0..4], b"RF64");
        assert_eq!(&h[12..16], b"ds64");
        assert_eq!(u64::from_le_bytes(h[28..36].try_into().unwrap()), 1100 * 4);
        assert_eq!(u64::from_le_bytes(h[36..44].try_into().unwrap()), 1100);
        assert_eq!(read_info(&p).unwrap().frames, 1100);
    }
}
