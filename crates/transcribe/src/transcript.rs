//! `transcript.json` and `transcript.txt`: whisper's segments cut into sentences, the tracks merged
//! by time, each sentence with its speaker and language.
//!
//! Speakers come from the tracks: the microphone is the user («Я»), system audio is everyone else
//! («Собеседники»). Real diarization is phase 4.

use recsky_recorder::TrackKind;
use serde::{Deserialize, Serialize};

pub const TRANSCRIPT_JSON: &str = "transcript.json";
pub const TRANSCRIPT_TXT: &str = "transcript.txt";
pub const FORMAT_VERSION: u32 = 1;

/// A segment from whisper with the language of its chunk; seconds in recording time.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub start: f64,
    pub end: f64,
    pub text: String,
    pub lang: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Transcript {
    pub version: u32,
    /// RFC 3339, local time.
    pub created_at: String,
    /// What was asked for: `auto`, `ru` or `en`.
    pub language: crate::Language,
    /// The languages that came out, most used first.
    pub languages: Vec<String>,
    pub model: String,
    /// `vulkan` or `cpu`; both when the GPU failed partway.
    pub backend: String,
    pub device: String,
    pub tracks: Vec<TrackInfo>,
    /// All tracks, by start time.
    pub sentences: Vec<Sentence>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackInfo {
    pub file: String,
    pub kind: TrackKind,
    pub speaker: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sentence {
    pub start: f64,
    pub end: f64,
    pub text: String,
    pub lang: String,
    pub speaker: String,
    /// The track's file.
    pub track: String,
}

pub fn speaker_for(kind: TrackKind) -> &'static str {
    match kind {
        TrackKind::Microphone => "Я",
        TrackKind::System => "Собеседники",
        TrackKind::App => "Приложение",
    }
}

/// A pause this long ends a sentence even without a full stop.
const PAUSE_BREAK_SEC: f64 = 3.0;

/// Words after which a full stop does not end the sentence.
const ABBREVIATIONS: &[&str] = &[
    "mr", "mrs", "ms", "dr", "st", "prof", "vs", "etc", "e.g", "i.e", "т", "г", "им", "ул", "стр",
    "др", "пр", "т.е", "т.д", "т.п", "т.к", "т.н",
];

/// Cuts segments into sentences at `.`, `!`, `?` and `…` followed by a space and something that is
/// not a lowercase letter. A sentence also ends where the language changes and at long pauses.
/// Times inside a segment are interpolated by character position.
pub fn sentences(pieces: &[Piece]) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    let mut cur: Option<Piece> = None;
    let mut last_end = f64::NEG_INFINITY;
    for p in pieces {
        let text = p.text.trim();
        if text.is_empty() {
            continue;
        }
        if let Some(c) = &cur {
            if c.lang != p.lang || p.start - last_end > PAUSE_BREAK_SEC {
                out.push(cur.take().unwrap());
            }
        }
        last_end = p.end;
        let chars: Vec<char> = text.chars().collect();
        let n = chars.len();
        let at = |k: usize| p.start + (p.end - p.start) * k as f64 / n as f64;
        let mut from = 0;
        for k in boundaries(&chars) {
            let part: String = chars[from..k].iter().collect();
            let part = part.trim();
            if !part.is_empty() {
                append(&mut cur, part, at(from), at(k), &p.lang);
            }
            if let Some(c) = cur.take() {
                out.push(c);
            }
            from = k;
        }
        let rest: String = chars[from..].iter().collect();
        let rest = rest.trim();
        if !rest.is_empty() {
            append(&mut cur, rest, at(from), p.end, &p.lang);
        }
    }
    out.extend(cur);
    out
}

fn append(cur: &mut Option<Piece>, text: &str, start: f64, end: f64, lang: &str) {
    match cur {
        Some(c) => {
            c.text.push(' ');
            c.text.push_str(text);
            c.end = end;
        }
        None => {
            *cur = Some(Piece {
                start,
                end,
                text: text.to_string(),
                lang: lang.to_string(),
            })
        }
    }
}

/// Char positions just after each sentence end inside one segment's text.
fn boundaries(chars: &[char]) -> Vec<usize> {
    let is_end = |c: char| matches!(c, '.' | '!' | '?' | '…');
    let is_close = |c: char| matches!(c, '"' | '»' | '”' | '\'' | ')' | ']');
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if !is_end(chars[i]) {
            i += 1;
            continue;
        }
        let dot_only = chars[i] == '.';
        let word_end = i;
        let mut j = i;
        while j < chars.len() && (is_end(chars[j]) || is_close(chars[j])) {
            j += 1;
        }
        let single_dot = dot_only && j == i + 1;
        if j == chars.len() {
            out.push(j);
            break;
        }
        let next = chars[j..].iter().find(|c| !c.is_whitespace());
        let spaced = chars[j].is_whitespace();
        let lowercase_next = next.is_some_and(|c| c.is_lowercase());
        if spaced && !lowercase_next && !(single_dot && abbreviation(&chars[..word_end])) {
            out.push(j);
        }
        i = j;
    }
    out
}

/// Whether the word right before a full stop is a known abbreviation.
fn abbreviation(before: &[char]) -> bool {
    let start = before
        .iter()
        .rposition(|c| c.is_whitespace() || matches!(c, '(' | '"' | '«'))
        .map(|p| p + 1)
        .unwrap_or(0);
    let word: String = before[start..].iter().collect::<String>().to_lowercase();
    !word.is_empty() && ABBREVIATIONS.contains(&word.as_str())
}

/// `[HH:MM:SS] Speaker: text`, one sentence per line; without the speaker when there is one track.
pub fn render_txt(t: &Transcript) -> String {
    let named = t.tracks.len() > 1;
    let mut s = String::new();
    for x in &t.sentences {
        s.push('[');
        s.push_str(&clock(x.start));
        s.push_str("] ");
        if named {
            s.push_str(&x.speaker);
            s.push_str(": ");
        }
        s.push_str(&x.text);
        s.push('\n');
    }
    s
}

/// `HH:MM:SS` of a time in seconds.
pub fn clock(sec: f64) -> String {
    let t = sec.max(0.0) as u64;
    format!("{:02}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60)
}

/// The languages of the sentences, by how much text each has.
pub fn languages(sentences: &[Sentence]) -> Vec<String> {
    let mut count: Vec<(String, usize)> = Vec::new();
    for s in sentences {
        match count.iter_mut().find(|(l, _)| *l == s.lang) {
            Some((_, n)) => *n += s.text.len(),
            None => count.push((s.lang.clone(), s.text.len())),
        }
    }
    count.sort_by_key(|a| std::cmp::Reverse(a.1));
    count.into_iter().map(|(l, _)| l).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(start: f64, end: f64, text: &str, lang: &str) -> Piece {
        Piece {
            start,
            end,
            text: text.into(),
            lang: lang.into(),
        }
    }

    fn texts(v: &[Piece]) -> Vec<&str> {
        v.iter().map(|p| p.text.as_str()).collect()
    }

    #[test]
    fn splits_at_sentence_ends_and_joins_across_segments() {
        let s = sentences(&[
            piece(0.0, 4.0, " Привет, давай обсудим", "ru"),
            piece(4.0, 8.0, " новую задачу. Это важно!", "ru"),
            piece(8.0, 10.0, " Да?", "ru"),
        ]);
        assert_eq!(
            texts(&s),
            vec!["Привет, давай обсудим новую задачу.", "Это важно!", "Да?"]
        );
        assert_eq!(s[0].start, 0.0);
        // «новую задачу.» is 13 of the 24 characters of the second segment.
        assert!((s[0].end - (4.0 + 4.0 * 13.0 / 24.0)).abs() < 1e-9);
        assert_eq!(s[1].end, 8.0);
        assert_eq!((s[2].start, s[2].end), (8.0, 10.0));
    }

    #[test]
    fn language_changes_and_long_pauses_end_a_sentence() {
        let s = sentences(&[
            piece(0.0, 3.0, "Привет, давай обсудим новую задачу", "ru"),
            piece(
                3.0,
                6.0,
                "We need to check the implementation before release.",
                "en",
            ),
            piece(6.0, 7.0, "and then", "en"),
            piece(12.0, 13.0, "Later on", "en"),
        ]);
        assert_eq!(
            texts(&s),
            vec![
                "Привет, давай обсудим новую задачу",
                "We need to check the implementation before release.",
                "and then",
                "Later on"
            ]
        );
        assert_eq!(s[1].lang, "en");
    }

    #[test]
    fn abbreviations_decimals_and_lowercase_do_not_split() {
        let s = sentences(&[piece(
            0.0,
            10.0,
            "Dr. Watson came at 3.5 p.m. today. Т.е. мы ждали, т. е. долго… Потом «Готово». OK",
            "en",
        )]);
        assert_eq!(
            texts(&s),
            vec![
                "Dr. Watson came at 3.5 p.m. today.",
                "Т.е. мы ждали, т. е. долго…",
                "Потом «Готово».",
                "OK"
            ]
        );
    }

    #[test]
    fn renders_lines_with_clock_and_speaker() {
        let mut t = Transcript {
            version: FORMAT_VERSION,
            created_at: "2026-12-08T22:00:00+02:00".into(),
            language: crate::Language::Auto,
            languages: vec!["ru".into()],
            model: "ggml-small.bin".into(),
            backend: "cpu".into(),
            device: "cpu".into(),
            tracks: vec![
                TrackInfo {
                    file: "system-audio.wav".into(),
                    kind: TrackKind::System,
                    speaker: "Собеседники".into(),
                },
                TrackInfo {
                    file: "microphone.wav".into(),
                    kind: TrackKind::Microphone,
                    speaker: "Я".into(),
                },
            ],
            sentences: vec![
                Sentence {
                    start: 3.2,
                    end: 5.0,
                    text: "Привет.".into(),
                    lang: "ru".into(),
                    speaker: "Я".into(),
                    track: "microphone.wav".into(),
                },
                Sentence {
                    start: 3725.0,
                    end: 3727.0,
                    text: "Hi.".into(),
                    lang: "en".into(),
                    speaker: "Собеседники".into(),
                    track: "system-audio.wav".into(),
                },
            ],
        };
        assert_eq!(
            render_txt(&t),
            "[00:00:03] Я: Привет.\n[01:02:05] Собеседники: Hi.\n"
        );
        t.tracks.pop();
        assert_eq!(render_txt(&t), "[00:00:03] Привет.\n[01:02:05] Hi.\n");
        assert_eq!(languages(&t.sentences), vec!["ru", "en"]);
    }
}
