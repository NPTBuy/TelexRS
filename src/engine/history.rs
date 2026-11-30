//! Keystroke origin tracking, WordSnapshot, and history buffer management.

use super::unicode_map::{to_vietnamese_uppercase, Tone};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeystrokeOrigin {
    Char(u8),
    Modifier(u8),
    Tone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaggedKeystroke {
    pub ch: char,
    pub is_upper: bool,
    pub origin: KeystrokeOrigin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LastModifier {
    None,
    StrokeD { idx: usize },
    Circumflex { idx: usize, orig_char: char },
    HornWStandalone { idx: usize },
    HornWSingle { idx: usize, orig_char: char },
    HornWPair { idx1: usize, orig1: char, idx2: usize, orig2: char },
    Tone(Tone),
    ToneRemoved { removed_tone: Tone },
}

/// Snapshot of a committed word for the Word History buffer (capped at 8 words)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordSnapshot {
    pub raw_chars: Vec<(char, bool)>,
    pub tone: Tone,
    pub last_modifier: LastModifier,
    pub current_display: String,
    pub keystrokes: Vec<TaggedKeystroke>,
    pub is_non_vietnamese: bool,
    pub leading_separators: usize,
}

/// Format raw keystrokes into a destination String buffer without new heap allocations
#[inline]
pub fn rebuild_raw_string_into(keystrokes: &[TaggedKeystroke], out: &mut String) {
    out.clear();
    for k in keystrokes {
        out.push(if k.is_upper {
            to_vietnamese_uppercase(k.ch)
        } else {
            k.ch
        });
    }
}

/// Convenience function returning a newly allocated String from keystrokes
#[inline]
pub fn rebuild_raw_string(keystrokes: &[TaggedKeystroke]) -> String {
    let mut s = String::with_capacity(keystrokes.len() * 2);
    rebuild_raw_string_into(keystrokes, &mut s);
    s
}
