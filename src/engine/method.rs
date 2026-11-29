//! Pluggable Input Method Abstraction.
//!
//! Defines the zero-allocation `InputMethod` trait and `InputMethodKind` enum.
//! Allows seamless switching between Telex and VNI (in v0.2.0) with zero-cost
//! static dispatch.

use super::history::{LastModifier, TaggedKeystroke};
use super::unicode_map::Tone;

/// Supported Vietnamese input method kinds
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputMethodKind {
    Telex,
}

/// Lightweight mutable view of active syllable state passed to input methods
pub struct SyllableBuffer<'a> {
    pub raw_chars: &'a mut Vec<(char, bool)>,
    pub keystrokes: &'a mut Vec<TaggedKeystroke>,
    pub tone: &'a mut Tone,
    pub last_modifier: &'a mut LastModifier,
}

/// Pluggable interface for Vietnamese input methods (Telex, VNI, etc.)
pub trait InputMethod: Default + Clone {
    /// Return the kind of this input method
    fn kind(&self) -> InputMethodKind;

    /// Whether this input method intercepts digit keys `0-9` as modifier/accent keys.
    /// Returns `false` for Telex (digits separate/commit syllables).
    /// Returns `true` for VNI (digits 0-9 encode tones and accents).
    fn accepts_digit_keys(&self) -> bool {
        false
    }

    /// Try double-key undo for immediate repeat of modifier (e.g. `aa` -> `a`, `ww` -> `w`, `ss` -> `s`).
    /// Returns `true` if an undo was performed.
    fn try_undo_repeat(
        &mut self,
        lower: char,
        is_upper: bool,
        buf: &mut SyllableBuffer<'_>,
    ) -> bool;

    /// Try applying input method transformations (circumflex, horn/breve, stroke-d, tone marks).
    /// Returns `true` if a transformation was applied.
    fn try_modify(
        &mut self,
        lower: char,
        is_upper: bool,
        buf: &mut SyllableBuffer<'_>,
    ) -> bool;
}
