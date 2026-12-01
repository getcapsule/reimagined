use crate::Error;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    pub at_ms: u64,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<Word>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Word {
    pub at_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedLyrics {
    pub(crate) lines: Vec<Line>,
    pub(crate) offset_ms: i64,
}

impl SyncedLyrics {
    pub fn lines(&self) -> &[Line] {
        &self.lines
    }
    pub fn has_words(&self) -> bool {
        self.lines.iter().any(|line| !line.words.is_empty())
    }
    pub fn adjusted_position(&self, position_ms: u64, user_offset_ms: i64) -> i128 {
        i128::from(position_ms) + i128::from(user_offset_ms) + i128::from(self.offset_ms)
    }
    pub fn active_lines(&self, position_ms: u64, user_offset_ms: i64) -> &[Line] {
        let at = self.adjusted_position(position_ms, user_offset_ms);
        if at < 0 {
            return &[];
        }
        let end = self
            .lines
            .partition_point(|line| i128::from(line.at_ms) <= at);
        if end == 0 {
            return &[];
        }
        let start =
            self.lines[..end].partition_point(|line| line.at_ms < self.lines[end - 1].at_ms);
        &self.lines[start..end]
    }

    pub fn plain_text(&self) -> String {
        self.lines
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

pub fn parse_lrc(input: &str) -> Result<SyncedLyrics, Error> {
    const MAX_LINES: usize = 20_000;
    if input.len() > crate::http::MAX_RESPONSE_BYTES {
        return Err(Error::TooLarge);
    }
    let mut expanded_bytes = 0usize;
    let mut result = SyncedLyrics {
        lines: Vec::new(),
        offset_ms: 0,
    };
    for raw in input.trim_start_matches('\u{feff}').lines() {
        let mut rest = raw.trim_end_matches('\r');
        let mut stamps = Vec::new();
        while let Some(tag) = rest.strip_prefix('[').and_then(|s| s.split_once(']')) {
            if let Some(value) = tag.0.strip_prefix("offset:") {
                result.offset_ms = value
                    .trim()
                    .parse()
                    .map_err(|_| Error::Invalid("LRC offset"))?;
            } else if let Some(ms) = timestamp(tag.0) {
                if stamps.len().saturating_add(result.lines.len()) >= MAX_LINES {
                    return Err(Error::TooLarge);
                }
                stamps.push(ms);
            } else if !stamps.is_empty() {
                break;
            }
            rest = tag.1;
        }
        let additional = rest
            .len()
            .checked_mul(stamps.len())
            .ok_or(Error::TooLarge)?;
        expanded_bytes = expanded_bytes
            .checked_add(additional)
            .ok_or(Error::TooLarge)?;
        if expanded_bytes > crate::http::MAX_RESPONSE_BYTES {
            return Err(Error::TooLarge);
        }
        let base = stamps.first().copied().unwrap_or(0);
        for at_ms in stamps {
            let (text, words) = inline_words(rest, base, at_ms)?;
            result.lines.push(Line { at_ms, text, words });
        }
    }
    if !result.lines.iter().any(|line| !line.text.trim().is_empty()) {
        return Err(Error::Invalid("No usable timed lyrics"));
    }
    result.lines.sort_by_key(|line| line.at_ms);
    Ok(result)
}

fn inline_words(input: &str, base: u64, at_ms: u64) -> Result<(String, Vec<Word>), Error> {
    let mut text = String::new();
    let mut words: Vec<Word> = Vec::new();
    let mut rest = input;
    let mut previous = base;
    let mut untimed_prefix = false;
    while let Some(start) = rest.find('<') {
        let Some(end) = rest[start..].find('>').map(|end| start + end) else {
            break;
        };
        let Some(time) = timestamp(&rest[start + 1..end]) else {
            break;
        };
        if time < previous {
            return Err(Error::Invalid("Non-monotonic word timestamps"));
        }
        let prefix = &rest[..start];
        text.push_str(prefix);
        if let Some(word) = words.last_mut() {
            word.text.push_str(prefix);
        } else {
            untimed_prefix = !prefix.trim().is_empty();
        }
        words.push(Word {
            at_ms: at_ms
                .checked_add(time - base)
                .ok_or(Error::Invalid("Word timestamp overflow"))?,
            text: if words.is_empty() {
                prefix.to_owned()
            } else {
                String::new()
            },
        });
        previous = time;
        rest = &rest[end + 1..];
    }
    text.push_str(rest);
    if let Some(word) = words.last_mut() {
        word.text.push_str(rest);
    }
    words.retain(|word| !word.text.is_empty());
    if untimed_prefix {
        words.clear();
    }
    Ok((text, words))
}

fn timestamp(value: &str) -> Option<u64> {
    let (minutes, seconds) = value.split_once(':')?;
    if minutes.is_empty() || !minutes.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (seconds, fraction) = seconds.split_once('.').unwrap_or((seconds, ""));
    if seconds.len() != 2
        || !seconds.bytes().all(|b| b.is_ascii_digit())
        || fraction.len() > 3
        || !fraction.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let seconds: u64 = seconds.parse().ok()?;
    if seconds >= 60 {
        return None;
    }
    let sub = if fraction.is_empty() {
        0
    } else {
        fraction.parse::<u64>().ok()? * 10_u64.pow(3 - fraction.len() as u32)
    };
    minutes
        .parse::<u64>()
        .ok()?
        .checked_mul(60_000)?
        .checked_add(seconds * 1000)?
        .checked_add(sub)
}
