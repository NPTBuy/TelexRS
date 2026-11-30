//! Pure-Rust Vietnamese IME Engine & Architecture.
//!
//! Provides the core `ImeEngine<M: InputMethod>` model with static dispatch,
//! zero-allocation display swapping, and modular syllable & orthography processing.

pub mod english;
pub mod history;
pub mod method;
pub mod syllable;
pub mod telex;
pub mod unicode_map;

pub use english::{
    has_camel_or_pascal_case, has_foreign_initial_consonants, has_invalid_syllable_structure,
    has_literal_z,
};
pub use history::{
    rebuild_raw_string, rebuild_raw_string_into, KeystrokeOrigin, LastModifier, TaggedKeystroke,
    WordSnapshot,
};
pub use method::{InputMethod, InputMethodKind, SyllableBuffer};
pub use syllable::{
    build_syllable_with_tone, build_syllable_with_tone_into, ends_with_stop_consonant,
    find_vowel_pair, select_tone_vowel_index,
};
pub use telex::{TelexEngine, TelexMethod};
pub use unicode_map::Tone;

/// Engine action resulting from an input keystroke or backspace
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineAction {
    /// Keystroke is passed through unmodified; engine records it
    PassThrough,
    /// Backspace `delete_count` characters from screen, then type `replacement`
    Transform {
        delete_count: usize,
        replacement: String,
    },
    /// Reset word boundary state (e.g. on whitespace, punctuation, mouse clicks)
    Reset,
}

/// Unified Vietnamese Input Method Engine.
/// Generic over `M: InputMethod` to ensure zero-cost static dispatch (no vtables or heap allocations).
#[derive(Debug, Clone)]
pub struct ImeEngine<M: InputMethod = TelexMethod> {
    /// Raw characters of the syllable: (char, is_uppercase)
    pub raw_chars: Vec<(char, bool)>,
    /// Origin-tagged keystrokes typed for the current word
    pub keystrokes: Vec<TaggedKeystroke>,
    /// Active tone applied to this syllable
    pub tone: Tone,
    /// Last applied modifier (for single-key undo on repeat)
    pub last_modifier: LastModifier,
    /// Displayed string currently representing this syllable
    pub current_display: String,
    /// Scratch buffer for zero-allocation display updates on the hot path
    scratch_display: String,
    /// Committed word history stack (capped at 8 words)
    pub history: Vec<WordSnapshot>,
    /// Track consecutive trailing separators (e.g. spaces) after committed words
    pub trailing_separators: usize,
    /// Flag indicating the current word is locked as non-Vietnamese (raw/English)
    pub is_non_vietnamese: bool,
    /// Pluggable input method implementation (Telex, VNI, etc.)
    pub method: M,
}

impl<M: InputMethod> Default for ImeEngine<M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<M: InputMethod> ImeEngine<M> {
    /// Create a new IME engine instance with the default input method
    pub fn new() -> Self {
        Self::with_method(M::default())
    }

    /// Create a new IME engine with a specified input method instance
    pub fn with_method(method: M) -> Self {
        Self {
            raw_chars: Vec::with_capacity(24),
            keystrokes: Vec::with_capacity(24),
            tone: Tone::None,
            last_modifier: LastModifier::None,
            current_display: String::with_capacity(32),
            scratch_display: String::with_capacity(32),
            history: Vec::with_capacity(8),
            trailing_separators: 0,
            is_non_vietnamese: false,
            method,
        }
    }

    /// Check if the active input method accepts digit keys `0-9`
    #[inline]
    pub fn accepts_digit_keys(&self) -> bool {
        self.method.accepts_digit_keys()
    }

    /// Reset active syllable buffer cleanly (does not clear history stack)
    pub fn reset(&mut self) {
        self.raw_chars.clear();
        self.keystrokes.clear();
        self.tone = Tone::None;
        self.last_modifier = LastModifier::None;
        self.current_display.clear();
        self.scratch_display.clear();
        self.is_non_vietnamese = false;
    }

    /// Hard reset: clear both active syllable buffer AND entire history stack
    pub fn hard_reset(&mut self) {
        self.reset();
        self.history.clear();
        self.trailing_separators = 0;
    }

    /// Commit the current word buffer into the word history stack (capped at 8)
    pub fn commit_current_word(&mut self) {
        if !self.raw_chars.is_empty() {
            if self.history.len() >= 8 {
                self.history.remove(0);
            }
            self.history.push(WordSnapshot {
                raw_chars: self.raw_chars.clone(),
                tone: self.tone,
                last_modifier: self.last_modifier,
                current_display: self.current_display.clone(),
                keystrokes: self.keystrokes.clone(),
                is_non_vietnamese: self.is_non_vietnamese,
                leading_separators: self.trailing_separators,
            });
            self.reset();
            self.trailing_separators = 1;
        } else if !self.history.is_empty() {
            self.trailing_separators += 1;
        }
    }

    /// Check if current word contains a literal 'z' / 'Z'
    #[inline]
    pub fn has_literal_z(&self) -> bool {
        english::has_literal_z(&self.raw_chars)
    }

    /// Check if current keystrokes represent camelCase or PascalCase
    #[inline]
    pub fn has_camel_or_pascal_case(&self) -> bool {
        english::has_camel_or_pascal_case(&self.keystrokes)
    }

    /// Check if word starts with foreign initial consonants
    #[inline]
    pub fn has_foreign_initial_consonants(&self) -> bool {
        english::has_foreign_initial_consonants(&self.raw_chars)
    }

    /// Check if active syllable buffer violates Vietnamese syllable structure
    #[inline]
    pub fn has_invalid_syllable_structure(&self) -> bool {
        english::has_invalid_syllable_structure(
            &self.raw_chars,
            &self.keystrokes,
            self.tone,
            self.last_modifier,
        )
    }

    /// Trigger retroactive rollback to raw keystrokes and lock word as non-Vietnamese
    pub fn trigger_rollback(&mut self) -> EngineAction {
        self.is_non_vietnamese = true;
        self.tone = Tone::None;
        self.last_modifier = LastModifier::None;
        self.raw_chars.clear();
        for k in &self.keystrokes {
            self.raw_chars.push((k.ch, k.is_upper));
        }
        for (i, k) in self.keystrokes.iter_mut().enumerate() {
            k.origin = KeystrokeOrigin::Char(i as u8);
        }
        rebuild_raw_string_into(&self.keystrokes, &mut self.scratch_display);
        let action = self.compute_action(&self.scratch_display, true);
        std::mem::swap(&mut self.current_display, &mut self.scratch_display);
        action
    }

    /// Post-process an applied transformation: if it resulted in an invalid syllable structure, rollback!
    fn post_process_transform(&mut self, action: EngineAction) -> EngineAction {
        if self.has_invalid_syllable_structure() {
            return self.trigger_rollback();
        }
        action
    }

    /// Rebuild string from exact raw keystrokes
    #[inline]
    pub fn rebuild_raw_string(&self) -> String {
        history::rebuild_raw_string(&self.keystrokes)
    }

    /// Rebuild display string from current `raw_chars` with active tone applied
    #[inline]
    pub fn rebuild_display(&self) -> String {
        syllable::build_syllable_with_tone(&self.raw_chars, self.tone)
    }

    /// Build the full Vietnamese syllable with proper tone placement
    #[inline]
    pub fn build_syllable_with_tone(&self, tone: Tone) -> String {
        syllable::build_syllable_with_tone(&self.raw_chars, tone)
    }

    /// Check if word buffer ends in Vietnamese stop consonants: c, ch, p, t
    #[inline]
    pub fn ends_with_stop_consonant(&self) -> bool {
        syllable::ends_with_stop_consonant(&self.raw_chars)
    }

    /// Handle Backspace key: Smart Backspace Popping with Origin-Tagged Alignment
    pub fn backspace(&mut self) {
        if !self.raw_chars.is_empty() {
            let popped_idx = self.raw_chars.len() - 1;
            self.raw_chars.pop();
            self.last_modifier = LastModifier::None;

            if self.raw_chars.is_empty() {
                self.keystrokes.clear();
                self.tone = Tone::None;
                self.current_display.clear();
                self.scratch_display.clear();
                self.is_non_vietnamese = false;
            } else {
                let has_vowel = self
                    .raw_chars
                    .iter()
                    .any(|&(c, _)| unicode_map::is_vowel_char(c));
                if !has_vowel {
                    self.tone = Tone::None;
                }

                // Origin-tagged alignment: purge keystrokes belonging to popped char
                self.keystrokes.retain(|k| match k.origin {
                    KeystrokeOrigin::Char(idx) | KeystrokeOrigin::Modifier(idx) => {
                        (idx as usize) != popped_idx
                    }
                    KeystrokeOrigin::Tone => has_vowel && self.tone != Tone::None,
                });

                if self.is_non_vietnamese {
                    // Re-evaluate if remaining word is still non-Vietnamese
                    let still_foreign = self.has_camel_or_pascal_case()
                        || self.has_literal_z()
                        || self.has_foreign_initial_consonants()
                        || self.has_invalid_syllable_structure();

                    self.is_non_vietnamese = still_foreign;
                    if self.is_non_vietnamese {
                        rebuild_raw_string_into(&self.keystrokes, &mut self.current_display);
                    } else {
                        build_syllable_with_tone_into(
                            &self.raw_chars,
                            self.tone,
                            &mut self.current_display,
                        );
                    }
                } else {
                    build_syllable_with_tone_into(
                        &self.raw_chars,
                        self.tone,
                        &mut self.current_display,
                    );
                }
            }
        } else if !self.history.is_empty() {
            if self.trailing_separators > 1 {
                self.trailing_separators -= 1;
            } else if let Some(last_word) = self.history.pop() {
                self.raw_chars = last_word.raw_chars;
                self.tone = last_word.tone;
                self.last_modifier = last_word.last_modifier;
                self.current_display = last_word.current_display;
                self.keystrokes = last_word.keystrokes;
                self.is_non_vietnamese = last_word.is_non_vietnamese;
                // Restore separator count before this word so deleting it does not lose earlier spaces
                self.trailing_separators = last_word.leading_separators;
            } else {
                self.trailing_separators = 0;
            }
        } else {
            self.trailing_separators = 0;
            self.keystrokes.clear();
        }
    }

    /// Alias for backspace()
    #[inline]
    pub fn on_backspace(&mut self) {
        self.backspace();
    }

    /// Process an incoming keystroke character. Returns `EngineAction`.
    pub fn process_char(&mut self, ch: char) -> EngineAction {
        // If not an alphabetic letter (or accepted digit in VNI):
        // Commit current syllable to history if not empty, then reset
        let is_allowed_char =
            ch.is_alphabetic() || (self.method.accepts_digit_keys() && ch.is_ascii_digit());
        if !is_allowed_char {
            self.commit_current_word();
            return EngineAction::Reset;
        }

        let is_upper = ch.is_uppercase();
        let lower = ch.to_ascii_lowercase();

        // 1. Check double-key undo for immediate repeat of modifier
        {
            let mut buf = SyllableBuffer {
                raw_chars: &mut self.raw_chars,
                keystrokes: &mut self.keystrokes,
                tone: &mut self.tone,
                last_modifier: &mut self.last_modifier,
            };
            if self.method.try_undo_repeat(lower, is_upper, &mut buf) {
                build_syllable_with_tone_into(
                    &self.raw_chars,
                    self.tone,
                    &mut self.scratch_display,
                );
                let action = self.compute_action(&self.scratch_display, true);
                std::mem::swap(&mut self.current_display, &mut self.scratch_display);
                return action;
            }
        }

        // 2. Check camelCase or PascalCase (e.g. isOmnibox, userId, getData, PascalCase)
        let is_camel = is_upper && self.keystrokes.iter().any(|k| !k.is_upper);
        if is_camel {
            let idx = self.raw_chars.len() as u8;
            self.keystrokes.push(TaggedKeystroke {
                ch: lower,
                is_upper,
                origin: KeystrokeOrigin::Char(idx),
            });
            return self.trigger_rollback();
        }

        // 3. If already marked as non-Vietnamese, pass-through raw
        if self.is_non_vietnamese || self.has_literal_z() {
            let idx = self.raw_chars.len() as u8;
            self.raw_chars.push((lower, is_upper));
            self.keystrokes.push(TaggedKeystroke {
                ch: lower,
                is_upper,
                origin: KeystrokeOrigin::Char(idx),
            });
            self.last_modifier = LastModifier::None;
            rebuild_raw_string_into(&self.keystrokes, &mut self.scratch_display);
            let action = self.compute_action(&self.scratch_display, false);
            std::mem::swap(&mut self.current_display, &mut self.scratch_display);
            return action;
        }

        // 4. Check foreign initial consonants (e.g. f, j, z, w after undo, or clusters cl, pr, st, str, sw...)
        if self.has_foreign_initial_consonants() {
            let idx = self.raw_chars.len() as u8;
            self.raw_chars.push((lower, is_upper));
            self.keystrokes.push(TaggedKeystroke {
                ch: lower,
                is_upper,
                origin: KeystrokeOrigin::Char(idx),
            });
            return self.trigger_rollback();
        }

        // 5-8. Input Method modifier checks (stroke 'd', circumflex, horn/breve, tone keys)
        {
            let mut buf = SyllableBuffer {
                raw_chars: &mut self.raw_chars,
                keystrokes: &mut self.keystrokes,
                tone: &mut self.tone,
                last_modifier: &mut self.last_modifier,
            };
            if self.method.try_modify(lower, is_upper, &mut buf) {
                build_syllable_with_tone_into(
                    &self.raw_chars,
                    self.tone,
                    &mut self.scratch_display,
                );
                let action = self.compute_action(&self.scratch_display, true);
                std::mem::swap(&mut self.current_display, &mut self.scratch_display);
                return self.post_process_transform(action);
            }
        }

        // 9. Default: append character to word buffer
        let idx = self.raw_chars.len() as u8;
        self.raw_chars.push((lower, is_upper));
        self.keystrokes.push(TaggedKeystroke {
            ch: lower,
            is_upper,
            origin: KeystrokeOrigin::Char(idx),
        });
        self.last_modifier = LastModifier::None;

        if self.has_invalid_syllable_structure() {
            return self.trigger_rollback();
        }

        build_syllable_with_tone_into(&self.raw_chars, self.tone, &mut self.scratch_display);
        let force_transform = self.tone != Tone::None && !self.scratch_display.ends_with(ch);
        let action = self.compute_action(&self.scratch_display, force_transform);
        std::mem::swap(&mut self.current_display, &mut self.scratch_display);
        action
    }

    /// Compute minimal delete_count and replacement string between current_display and new_display
    pub fn compute_action(&self, new_display: &str, is_transform: bool) -> EngineAction {
        if !is_transform && self.current_display == new_display {
            return EngineAction::PassThrough;
        }

        // Find common prefix without collecting chars into heap Vec
        let mut common_prefix_bytes = 0;
        let mut common_prefix_chars = 0;

        for (c1, c2) in self.current_display.chars().zip(new_display.chars()) {
            if c1 == c2 {
                common_prefix_chars += 1;
                common_prefix_bytes += c1.len_utf8();
            } else {
                break;
            }
        }

        let delete_count = self.current_display.chars().count() - common_prefix_chars;
        let replacement = &new_display[common_prefix_bytes..];

        if delete_count == 0 && replacement.chars().count() == 1 && !is_transform {
            EngineAction::PassThrough
        } else {
            EngineAction::Transform {
                delete_count,
                replacement: replacement.to_string(),
            }
        }
    }
}
