//! Speech into chunks for whisper, and long tracks into windows that fit in memory.
//!
//! whisper decodes 30 seconds at a time and picks one language per call. Chunks therefore end at
//! pauses, last at most 30 s, and each gets its own language. The phase 0 spike measured this:
//! the language was right in 20 of 22 chunks of a mixed recording, while one call over the whole
//! file translated everything into the language of its first 30 s.
//!
//! A track is read in windows of a few minutes. The last chunk of a window may go on in the next
//! one, so it is carried over instead of transcribed; memory stays bounded however long the
//! recording is.

/// Speech spans (sample ranges, in order) merged into chunks of at most `max` samples that start
/// and end at pauses. A single span longer than `max` is cut into equal parts.
pub fn merge_speech(spans: &[(usize, usize)], max: usize) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for &(a, b) in spans {
        if b <= a {
            continue;
        }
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
    out
}

/// A detected chunk whose other language still gets more than this probability probably holds
/// both. On the phase 0 recordings chunks of one language left the other at most 0.002, while
/// chunks across a switch left it 0.016 to 0.46.
pub const MIXED_LANGUAGE_P: f32 = 0.01;

/// The speech spans inside `[start, end)`, clipped to it.
pub fn spans_within(spans: &[(usize, usize)], start: usize, end: usize) -> Vec<(usize, usize)> {
    spans
        .iter()
        .map(|&(a, b)| (a.max(start), b.min(end)))
        .filter(|(a, b)| b > a)
        .collect()
}

/// Splits a chunk that holds two languages: `spans` are its speech spans and `langs` the
/// language found for each (`None` where a span was too short to tell). Unknown spans take the
/// language before them (else after, else `fallback`); neighbours of one language are merged
/// into sub-chunks of at most `max` samples, so each can be transcribed in its own language.
pub fn regroup<'a>(
    spans: &[(usize, usize)],
    langs: &[Option<&'a str>],
    fallback: &'a str,
    max: usize,
) -> Vec<(usize, usize, &'a str)> {
    let known: Vec<&str> = (0..spans.len())
        .map(|i| {
            langs[..=i]
                .iter()
                .rev()
                .flatten()
                .next()
                .or_else(|| langs[i..].iter().flatten().next())
                .copied()
                .unwrap_or(fallback)
        })
        .collect();
    let mut out: Vec<(usize, usize, &str)> = Vec::new();
    for (&(a, b), lang) in spans.iter().zip(known) {
        match out.last_mut() {
            Some(last) if last.2 == lang && b - last.0 <= max => last.1 = b,
            _ => out.push((a, b, lang)),
        }
    }
    out
}

/// What to do with a window of `len` samples whose chunks are `chunks`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowPlan {
    /// Transcribe `chunks[..commit]` now.
    pub commit: usize,
    /// Keep the samples from here on for the next window.
    pub keep_from: usize,
}

/// At the end of the track every chunk is transcribed. Otherwise a last chunk that reaches into
/// the final `tail` samples is carried over, since speech may go on past the window; everything
/// else is transcribed, and only the `tail` is kept in case speech starts right at the edge.
/// What is kept is therefore at most one chunk plus `tail`.
pub fn plan_window(chunks: &[(usize, usize)], len: usize, eof: bool, tail: usize) -> WindowPlan {
    let edge = len.saturating_sub(tail);
    if eof {
        return WindowPlan {
            commit: chunks.len(),
            keep_from: len,
        };
    }
    match chunks.last() {
        Some(&(start, end)) if end > edge => WindowPlan {
            commit: chunks.len() - 1,
            keep_from: start,
        },
        Some(&(_, end)) => WindowPlan {
            commit: chunks.len(),
            keep_from: edge.max(end),
        },
        None => WindowPlan {
            commit: 0,
            keep_from: edge,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_up_to_the_limit_at_pauses() {
        let spans = [(0, 10), (12, 20), (25, 28), (40, 45)];
        assert_eq!(merge_speech(&spans, 30), vec![(0, 28), (40, 45)]);
        assert_eq!(merge_speech(&spans, 20), vec![(0, 20), (25, 45)]);
    }

    #[test]
    fn cuts_long_speech_into_equal_parts() {
        assert_eq!(
            merge_speech(&[(0, 70)], 30),
            vec![(0, 24), (24, 48), (48, 70)]
        );
        assert_eq!(merge_speech(&[(5, 5), (7, 6)], 30), vec![]);
    }

    #[test]
    fn regroups_a_mixed_chunk_by_language() {
        let spans = [(0, 10), (12, 20), (22, 23), (30, 40), (41, 50), (55, 56)];
        let langs = [Some("ru"), Some("ru"), None, Some("en"), Some("en"), None];
        assert_eq!(
            regroup(&spans, &langs, "ru", 100),
            vec![(0, 23, "ru"), (30, 56, "en")]
        );
        // Unknown at the start takes the first known language; the limit still holds.
        let langs = [None, Some("en"), Some("en"), Some("en"), Some("ru"), None];
        assert_eq!(
            regroup(&spans, &langs, "ru", 25),
            vec![(0, 23, "en"), (30, 40, "en"), (41, 56, "ru")]
        );
        assert_eq!(
            regroup(&spans[..2], &[None, None], "en", 100),
            vec![(0, 20, "en")]
        );
        assert_eq!(
            spans_within(&[(0, 10), (15, 25), (30, 40)], 5, 35),
            vec![(5, 10), (15, 25), (30, 35)]
        );
    }

    #[test]
    fn carries_over_only_a_chunk_at_the_edge() {
        let chunks = [(0, 100), (150, 300), (320, 480)];
        assert_eq!(
            plan_window(&chunks, 500, false, 32),
            WindowPlan {
                commit: 2,
                keep_from: 320
            }
        );
        // Speech that ended well before the edge is done: a long silence after one sentence
        // must not make the next window grow.
        assert_eq!(
            plan_window(&[(0, 100)], 500, false, 32),
            WindowPlan {
                commit: 1,
                keep_from: 468
            }
        );
        assert_eq!(
            plan_window(&chunks, 500, true, 32),
            WindowPlan {
                commit: 3,
                keep_from: 500
            }
        );
        assert_eq!(
            plan_window(&[], 500, false, 32),
            WindowPlan {
                commit: 0,
                keep_from: 468
            }
        );
        assert_eq!(
            plan_window(&[], 10, false, 32),
            WindowPlan {
                commit: 0,
                keep_from: 0
            }
        );
    }
}
