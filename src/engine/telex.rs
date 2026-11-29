//! Pure Rust Vietnamese Syllable Parser & Telex IME Engine.
//!
//! Replaces ad-hoc replacement with an architectural Vietnamese Syllable Model:
//! Initial Consonant (Phụ âm đầu) + Rhyme (Vần: Medial + Nucleus + Final Consonant) + Tone + Keystroke History.

use super::unicode_map::*;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LastModifier {
    None,
    StrokeD { idx: usize },
    Circumflex { idx: usize, orig_char: char },
    HornWStandalone { idx: usize },
    HornWSingle { idx: usize, orig_char: char },
    HornWPair { idx1: usize, orig1: char, idx2: usize, orig2: char },
    Tone(Tone),
    ToneRemoved { removed_tone: Tone },
}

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

/// Snapshot of a committed word for the Word History buffer
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordSnapshot {
    pub raw_chars: Vec<(char, bool)>,
    pub tone: Tone,
    pub(crate) last_modifier: LastModifier,
    pub current_display: String,
    pub keystrokes: Vec<TaggedKeystroke>,
    pub is_non_vietnamese: bool,
}

#[derive(Debug, Clone)]
pub struct TelexEngine {
    /// Raw characters of the syllable: (char, is_uppercase)
    pub raw_chars: Vec<(char, bool)>,
    /// Origin-tagged keystrokes typed for the current word
    pub keystrokes: Vec<TaggedKeystroke>,
    /// Active tone applied to this syllable
    pub tone: Tone,
    /// Last applied modifier (for single-key undo on repeat)
    last_modifier: LastModifier,
    /// Displayed string currently representing this syllable
    pub current_display: String,
    /// Committed word history stack (capped at 8 words)
    pub history: Vec<WordSnapshot>,
    /// Track consecutive trailing separators (e.g. spaces) after committed words
    pub trailing_separators: usize,
    /// Flag indicating the current word is locked as non-Vietnamese (raw/English)
    pub is_non_vietnamese: bool,
}

impl Default for TelexEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl TelexEngine {
    pub fn new() -> Self {
        Self {
            raw_chars: Vec::with_capacity(24),
            keystrokes: Vec::with_capacity(24),
            tone: Tone::None,
            last_modifier: LastModifier::None,
            current_display: String::with_capacity(32),
            history: Vec::with_capacity(8),
            trailing_separators: 0,
            is_non_vietnamese: false,
        }
    }

    /// Reset active syllable buffer cleanly (does not clear history stack)
    pub fn reset(&mut self) {
        self.raw_chars.clear();
        self.keystrokes.clear();
        self.tone = Tone::None;
        self.last_modifier = LastModifier::None;
        self.current_display.clear();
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
            });
            self.reset();
            self.trailing_separators = 1;
        } else if !self.history.is_empty() {
            self.trailing_separators += 1;
        }
    }

    /// Check if current word contains a literal 'z' / 'Z'.
    /// Because 'z' is not part of the Vietnamese alphabet, any word containing 'z'
    /// is treated as non-Vietnamese (English / foreign / raw) to prevent unintended
    /// subsequent Telex transforms on words like 'razer', 'azure', 'size', 'crazy', 'frozen', 'pizza', 'buzz'.
    #[inline]
    pub fn has_literal_z(&self) -> bool {
        self.raw_chars.iter().any(|&(c, _)| c == 'z' || c == 'Z')
    }

    /// Check if current keystrokes represent camelCase or PascalCase
    /// (an uppercase letter appearing after at least one lowercase letter)
    #[inline]
    pub fn has_camel_or_pascal_case(&self) -> bool {
        let mut seen_lower = false;
        for k in &self.keystrokes {
            if !k.is_upper {
                seen_lower = true;
            } else if seen_lower {
                return true;
            }
        }
        false
    }

    /// Check if word starts with foreign initial consonants
    /// - Single invalid consonants: 'f', 'j', 'z', 'w' (literal initial 'w' after undo)
    /// - Invalid 2-letter clusters: anything other than ch, gh, gi, kh, nh, ng, ph, qu, th, tr, dd
    /// - Invalid 3-letter clusters: anything other than ngh
    /// - 4+ initial consonants
    pub fn has_foreign_initial_consonants(&self) -> bool {
        let initial_len = match self.raw_chars.iter().position(|&(c, _)| is_vowel_char(c)) {
            Some(pos) => pos,
            None => self.raw_chars.len(),
        };

        match initial_len {
            0 => false,
            1 => matches!(self.raw_chars[0].0, 'f' | 'j' | 'z' | 'w'),
            2 => !matches!(
                (self.raw_chars[0].0, self.raw_chars[1].0),
                ('c', 'h')
                    | ('g', 'h')
                    | ('g', 'i')
                    | ('k', 'h')
                    | ('n', 'h')
                    | ('n', 'g')
                    | ('p', 'h')
                    | ('q', 'u')
                    | ('t', 'h')
                    | ('t', 'r')
                    | ('d', 'd')
            ),
            3 => (self.raw_chars[0].0, self.raw_chars[1].0, self.raw_chars[2].0) != ('n', 'g', 'h'),
            _ => true,
        }
    }

    /// Check if active syllable buffer violates Vietnamese syllable structure:
    /// 1. Tone followed by a vowel (e.g. 'cá' + 'e' -> 'case', 'mỏ' + 'e' -> 'more', 'sà' + 'e' -> 'safe')
    /// 2. English '-st' and '-xt' endings in keystrokes (e.g. 'post', 'test', 'cost', 'list', 'must', 'best', 'last', 'rest', 'text', 'next')
    /// 3. Stop consonants with Grave, Hook, or Tilde (phonetically invalid in Vietnamese)
    /// 4. V-C-V pattern in raw_chars (monosyllabic violation: vowel after post-vowel consonant)
    /// 5. Invalid final consonants or consonant clusters in raw_chars
    pub fn has_invalid_syllable_structure(&self) -> bool {
        if self.raw_chars.is_empty() {
            return false;
        }

        // 1. Check if a tone is active and a vowel was just typed (e.g. 'cá' + 'e', 'mỏ' + 'e')
        // Exception: circumflex modifier on identical vowel (e.g. 'đé' + 'e' -> 'đế')
        if self.tone != Tone::None && !matches!(self.last_modifier, LastModifier::Circumflex { .. }) {
            if let Some(last_k) = self.keystrokes.last() {
                if is_vowel_char(last_k.ch) {
                    return true;
                }
            }
        }

        // 2. Check English '-st' and '-xt' endings in keystrokes
        // e.g. 'post', 'test', 'cost', 'list', 'must', 'best', 'last', 'rest', 'text', 'next'
        if self.keystrokes.len() >= 3 {
            let len = self.keystrokes.len();
            let c_prev = self.keystrokes[len - 2].ch;
            let c_last = self.keystrokes[len - 1].ch;
            if (c_prev == 's' || c_prev == 'x') && c_last == 't' {
                // Preceded by a vowel
                if self.keystrokes[..len - 2].iter().any(|k| is_vowel_char(k.ch)) {
                    return true;
                }
            }
        }

        // 3. Stop consonants (c, ch, p, t) can NEVER have Tilde (~), Grave (`), or Hook (?)
        // (e.g. 'text' typed with 'x' then 't' produces 'tẽt' which is phonetically impossible)
        if self.ends_with_stop_consonant()
            && (self.tone == Tone::Tilde || self.tone == Tone::Grave || self.tone == Tone::Hook)
        {
            return true;
        }

        // 4. Check V-C-V pattern in raw_chars
        // In Vietnamese, all vowels in a syllable must be contiguous.
        // Once a consonant appears after a vowel, there can NEVER be another vowel.
        let mut first_vowel_seen = false;
        let mut consonant_after_vowel_seen = false;

        for &(c, _) in &self.raw_chars {
            let is_v = is_vowel_char(c);
            if !first_vowel_seen {
                if is_v {
                    first_vowel_seen = true;
                }
            } else if !consonant_after_vowel_seen {
                if !is_v {
                    consonant_after_vowel_seen = true;
                }
            } else {
                if is_v {
                    // Vowel after post-vowel consonant in raw_chars (e.g. 'code', 'time', 'name', 'data')
                    return true;
                }
            }
        }

        // 5. Check invalid final consonants in raw_chars
        if let Some(last_vowel_pos) = self.raw_chars.iter().rposition(|&(c, _)| is_vowel_char(c)) {
            let finals = &self.raw_chars[last_vowel_pos + 1..];

            if finals.len() == 1 {
                let fc = finals[0].0;
                let is_valid_single = match fc {
                    'c' | 'm' | 'n' | 'p' | 't' => true,
                    'k' => {
                        // Allow 'k' only for đắk / dak / đak
                        self.raw_chars.len() >= 3
                            && (self.raw_chars[0].0 == 'đ' || self.raw_chars[0].0 == 'd')
                            && (self.raw_chars[1].0 == 'a' || self.raw_chars[1].0 == 'ă')
                    }
                    _ => false,
                };

                if !is_valid_single {
                    return true;
                }
            } else if finals.len() == 2 {
                let c0 = finals[0].0;
                let c1 = finals[1].0;
                let is_valid_pair = (c0 == 'c' && c1 == 'h')
                    || (c0 == 'n' && c1 == 'g')
                    || (c0 == 'n' && c1 == 'h');

                if !is_valid_pair {
                    return true;
                }
            } else if finals.len() >= 3 {
                return true;
            }
        }

        false
    }

    /// Trigger retroactive rollback to raw keystrokes and lock word as non-Vietnamese
    fn trigger_rollback(&mut self) -> EngineAction {
        self.is_non_vietnamese = true;
        self.tone = Tone::None;
        self.last_modifier = LastModifier::None;
        self.raw_chars = self.keystrokes.iter().map(|k| (k.ch, k.is_upper)).collect();
        // In non-Vietnamese mode, all keystrokes are now literal characters
        for (i, k) in self.keystrokes.iter_mut().enumerate() {
            k.origin = KeystrokeOrigin::Char(i as u8);
        }
        let raw_str = self.rebuild_raw_string();
        let action = self.compute_action(&raw_str, true);
        self.current_display = raw_str;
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
    pub fn rebuild_raw_string(&self) -> String {
        self.keystrokes
            .iter()
            .map(|k| if k.is_upper { to_vietnamese_uppercase(k.ch) } else { k.ch })
            .collect()
    }

    /// Handle Backspace key: Smart Backspace Popping with Origin-Tagged Alignment
    /// - If active syllable buffer is non-empty: pop last rendered character, align keystrokes, re-evaluate display.
    /// - If active syllable buffer is empty and history is non-empty: pop most recent word from history back into active buffer.
    pub fn backspace(&mut self) {
        if !self.raw_chars.is_empty() {
            let popped_idx = self.raw_chars.len() - 1;
            self.raw_chars.pop();
            self.last_modifier = LastModifier::None;

            if self.raw_chars.is_empty() {
                self.keystrokes.clear();
                self.tone = Tone::None;
                self.current_display.clear();
                self.is_non_vietnamese = false;
            } else {
                let has_vowel = self.raw_chars.iter().any(|&(c, _)| is_vowel_char(c));
                if !has_vowel {
                    self.tone = Tone::None;
                }

                // Origin-tagged alignment: purge keystrokes belonging to popped char
                self.keystrokes.retain(|k| match k.origin {
                    KeystrokeOrigin::Char(idx) | KeystrokeOrigin::Modifier(idx) => (idx as usize) != popped_idx,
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
                        self.current_display = self.rebuild_raw_string();
                    } else {
                        self.current_display = self.rebuild_display();
                    }
                } else {
                    self.current_display = self.rebuild_display();
                }
            }
        } else if !self.history.is_empty() {
            if self.trailing_separators > 1 {
                self.trailing_separators -= 1;
            } else {
                self.trailing_separators = 0;
                if let Some(last_word) = self.history.pop() {
                    self.raw_chars = last_word.raw_chars;
                    self.tone = last_word.tone;
                    self.last_modifier = last_word.last_modifier;
                    self.current_display = last_word.current_display;
                    self.keystrokes = last_word.keystrokes;
                    self.is_non_vietnamese = last_word.is_non_vietnamese;
                }
            }
        } else {
            self.trailing_separators = 0;
            self.keystrokes.clear();
        }
    }

    /// Alias for backspace()
    pub fn on_backspace(&mut self) {
        self.backspace();
    }

    /// Process an incoming keystroke character. Returns `EngineAction`.
    pub fn process_char(&mut self, ch: char) -> EngineAction {
        // If not an alphabetic letter (space, tab, enter, punctuation, digits):
        // Commit current syllable to history if not empty, then reset
        if !ch.is_alphabetic() {
            self.commit_current_word();
            return EngineAction::Reset;
        }

        self.trailing_separators = 0;

        let is_upper = ch.is_uppercase();
        let lower = ch.to_ascii_lowercase();

        // 1. Check double-key undo for immediate repeat of modifier
        if let Some(action) = self.try_undo_repeat(lower, is_upper) {
            return action;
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
            let new_display = self.rebuild_raw_string();
            let action = self.compute_action(&new_display, false);
            self.current_display = new_display;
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

        // 5. Check 'd' stroke: 'd' + 'd' -> 'đ'
        if lower == 'd' {
            if let Some(action) = self.try_stroke_d(is_upper) {
                return self.post_process_transform(action);
            }
        }

        // 6. Check vowel circumflex: 'aa' -> 'â', 'ee' -> 'ê', 'oo' -> 'ô'
        if lower == 'a' || lower == 'e' || lower == 'o' {
            if let Some(action) = self.try_circumflex(lower, is_upper) {
                return self.post_process_transform(action);
            }
        }

        // 7. Check horn / breve ('w')
        if lower == 'w' {
            if let Some(action) = self.try_horn_breve(is_upper) {
                return self.post_process_transform(action);
            }
        }

        // 8. Check tone keys: 's', 'f', 'r', 'x', 'j', 'z'
        let tone = match lower {
            's' => Some(Tone::Acute),
            'f' => Some(Tone::Grave),
            'r' => Some(Tone::Hook),
            'x' => Some(Tone::Tilde),
            'j' => Some(Tone::Dot),
            'z' => Some(Tone::None),
            _ => None,
        };

        if let Some(target_tone) = tone {
            if let Some(action) = self.try_apply_tone(target_tone) {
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

        let new_display = self.rebuild_display();
        let action = self.compute_action(&new_display, false);
        self.current_display = new_display;
        action
    }

    /// Double-key undo handler: pressing modifier twice reverts to literal
    fn try_undo_repeat(&mut self, lower: char, is_upper: bool) -> Option<EngineAction> {
        let is_undo = match (self.last_modifier, lower) {
            (LastModifier::StrokeD { .. }, 'd') => true,
            (LastModifier::Circumflex { orig_char, .. }, k) if k == orig_char => true,
            (LastModifier::HornWStandalone { .. }, 'w') => true,
            (LastModifier::HornWSingle { .. }, 'w') => true,
            (LastModifier::HornWPair { .. }, 'w') => true,
            (LastModifier::Tone(t), k) => match (t, k) {
                (Tone::Acute, 's') => true,
                (Tone::Grave, 'f') => true,
                (Tone::Hook, 'r') => true,
                (Tone::Tilde, 'x') => true,
                (Tone::Dot, 'j') => true,
                _ => false,
            },
            (LastModifier::ToneRemoved { .. }, 'z') => true,
            _ => false,
        };

        if !is_undo {
            return None;
        }

        match self.last_modifier {
            LastModifier::StrokeD { idx } => {
                if idx < self.raw_chars.len() {
                    let (_, up) = self.raw_chars[idx];
                    self.raw_chars[idx] = ('d', up);
                }
                self.raw_chars.push(('d', is_upper));
            }
            LastModifier::Circumflex { idx, orig_char } => {
                if idx < self.raw_chars.len() {
                    let (_, up) = self.raw_chars[idx];
                    self.raw_chars[idx] = (orig_char, up);
                }
                self.raw_chars.push((orig_char, is_upper));
            }
            LastModifier::HornWStandalone { idx } => {
                // "Standalone w at the start of a syllable -> ư, and pressing w again (ww) reverts strictly to literal w (not uw)."
                if idx < self.raw_chars.len() {
                    self.raw_chars[idx] = ('w', is_upper);
                }
            }
            LastModifier::HornWSingle { idx, orig_char } => {
                // "u + w -> ư, and uw + w reverts to uw."
                if idx < self.raw_chars.len() {
                    let (_, up) = self.raw_chars[idx];
                    self.raw_chars[idx] = (orig_char, up);
                }
                self.raw_chars.push(('w', is_upper));
            }
            LastModifier::HornWPair { idx1, orig1, idx2, orig2 } => {
                if idx1 < self.raw_chars.len() && idx2 < self.raw_chars.len() {
                    let (_, up1) = self.raw_chars[idx1];
                    let (_, up2) = self.raw_chars[idx2];
                    self.raw_chars[idx1] = (orig1, up1);
                    self.raw_chars[idx2] = (orig2, up2);
                }
                self.raw_chars.push(('w', is_upper));
            }
            LastModifier::Tone(_) => {
                self.tone = Tone::None;
                self.raw_chars.push((lower, is_upper));
            }
            LastModifier::ToneRemoved { removed_tone } => {
                self.tone = removed_tone;
                self.raw_chars.push(('z', is_upper));
            }
            LastModifier::None => unreachable!(),
        }

        self.last_modifier = LastModifier::None;
        self.keystrokes = self
            .raw_chars
            .iter()
            .enumerate()
            .map(|(i, &(c, up))| TaggedKeystroke {
                ch: c,
                is_upper: up,
                origin: KeystrokeOrigin::Char(i as u8),
            })
            .collect();

        let new_display = self.rebuild_display();
        let action = self.compute_action(&new_display, true);
        self.current_display = new_display;
        Some(action)
    }

    /// Try transforming 'd' -> 'đ' / 'Đ'
    fn try_stroke_d(&mut self, is_upper: bool) -> Option<EngineAction> {
        if let Some((idx, &(last_c, last_up))) = self.raw_chars.iter().enumerate().rev().next() {
            if last_c == 'd' {
                self.raw_chars[idx] = ('đ', is_upper || last_up);
                self.last_modifier = LastModifier::StrokeD { idx };
                self.keystrokes.push(TaggedKeystroke {
                    ch: 'd',
                    is_upper,
                    origin: KeystrokeOrigin::Modifier(idx as u8),
                });

                let new_display = self.rebuild_display();
                let action = self.compute_action(&new_display, true);
                self.current_display = new_display;
                return Some(action);
            }
        }
        None
    }

    /// Try circumflex: 'a'->'â', 'e'->'ê', 'o'->'ô'
    fn try_circumflex(&mut self, lower: char, is_upper: bool) -> Option<EngineAction> {
        let modified_char = match lower {
            'a' => 'â',
            'e' => 'ê',
            'o' => 'ô',
            _ => return None,
        };

        // Scan backwards for a matching plain vowel (supporting delayed typing)
        for i in (0..self.raw_chars.len()).rev() {
            let (c, up) = self.raw_chars[i];
            if c == lower {
                // If there are consonants after this vowel, delayed circumflex is only valid
                // if this vowel is part of a compound diphthong/triphthong (e.g. 'ua' in 'tuần', 'ie' in 'tiếng'/'việt', 'uye' in 'duyệt').
                // Single vowels across consonants (e.g. 'a' across 't' in 'data') are English words.
                if i < self.raw_chars.len() - 1 {
                    let has_adjacent_vowel = (i > 0 && is_vowel_char(self.raw_chars[i - 1].0))
                        || (i + 1 < self.raw_chars.len() && is_vowel_char(self.raw_chars[i + 1].0));
                    if !has_adjacent_vowel {
                        return None;
                    }
                }

                self.raw_chars[i] = (modified_char, up || is_upper);
                self.last_modifier = LastModifier::Circumflex { idx: i, orig_char: lower };
                self.keystrokes.push(TaggedKeystroke {
                    ch: lower,
                    is_upper,
                    origin: KeystrokeOrigin::Modifier(i as u8),
                });

                let new_display = self.rebuild_display();
                let action = self.compute_action(&new_display, true);
                self.current_display = new_display;
                return Some(action);
            }
        }

        None
    }

    /// Try horn/breve ('w') rules:
    /// - Standalone 'w' at start of syllable -> 'ư'
    /// - 'uo' + 'w' -> 'ươ'
    /// - 'ua' + 'w' -> 'ưa' (NOT 'uă')
    /// - 'u' + 'w' -> 'ư'
    /// - 'o' + 'w' -> 'ơ'
    /// - 'a' + 'w' -> 'ă'
    fn try_horn_breve(&mut self, is_upper: bool) -> Option<EngineAction> {
        // 1. Standalone 'w' at start of syllable
        if self.raw_chars.is_empty() {
            self.raw_chars.push(('ư', is_upper));
            self.last_modifier = LastModifier::HornWStandalone { idx: 0 };
            self.keystrokes.push(TaggedKeystroke {
                ch: 'w',
                is_upper,
                origin: KeystrokeOrigin::Char(0),
            });

            let new_display = self.rebuild_display();
            let action = self.compute_action(&new_display, true);
            self.current_display = new_display;
            return Some(action);
        }

        // 2. Check compound 'uo' + 'w' -> 'ươ' (or 'uơ' for 'thuở', or 'qu' + 'ơ')
        if let Some((idx_u, idx_o)) = self.find_vowel_pair('u', 'o') {
            let (_, up_u) = self.raw_chars[idx_u];
            let (_, up_o) = self.raw_chars[idx_o];

            // In 'qu', 'u' is part of initial consonant, so only 'o' gets horn -> 'quơ' ('quở')
            let is_quo = idx_u == 1
                && (self.raw_chars[0].0 == 'q' || self.raw_chars[0].0 == 'Q');

            if is_quo {
                self.raw_chars[idx_o] = ('ơ', up_o);
                self.last_modifier = LastModifier::HornWSingle { idx: idx_o, orig_char: 'o' };
                self.keystrokes.push(TaggedKeystroke {
                    ch: 'w',
                    is_upper,
                    origin: KeystrokeOrigin::Modifier(idx_o as u8),
                });
                let new_display = self.rebuild_display();
                let action = self.compute_action(&new_display, true);
                self.current_display = new_display;
                return Some(action);
            }

            let is_thuo = idx_u == 2
                && self.raw_chars.len() == 4
                && (self.raw_chars[0].0 == 't' || self.raw_chars[0].0 == 'T')
                && (self.raw_chars[1].0 == 'h' || self.raw_chars[1].0 == 'H');

            if is_thuo {
                self.raw_chars[idx_u] = ('u', up_u);
                self.raw_chars[idx_o] = ('ơ', up_o);
            } else {
                self.raw_chars[idx_u] = ('ư', up_u);
                self.raw_chars[idx_o] = ('ơ', up_o);
            }

            self.last_modifier = LastModifier::HornWPair {
                idx1: idx_u,
                orig1: 'u',
                idx2: idx_o,
                orig2: 'o',
            };
            self.keystrokes.push(TaggedKeystroke {
                ch: 'w',
                is_upper,
                origin: KeystrokeOrigin::Modifier(idx_o as u8),
            });

            let new_display = self.rebuild_display();
            let action = self.compute_action(&new_display, true);
            self.current_display = new_display;
            return Some(action);
        }

        // 3. Check compound 'ua' + 'w' -> 'ưa' (or 'qu' + 'ă' for 'quăng')
        if let Some((idx_u, idx_a)) = self.find_vowel_pair('u', 'a') {
            let (_, up_u) = self.raw_chars[idx_u];
            let (_, up_a) = self.raw_chars[idx_a];

            // In 'qu', 'u' is part of initial consonant, so 'a' gets breve -> 'quă' ('quăng', 'quặng')
            let is_qua = idx_u == 1
                && (self.raw_chars[0].0 == 'q' || self.raw_chars[0].0 == 'Q');

            if is_qua {
                self.raw_chars[idx_a] = ('ă', up_a);
                self.last_modifier = LastModifier::HornWSingle { idx: idx_a, orig_char: 'a' };
                self.keystrokes.push(TaggedKeystroke {
                    ch: 'w',
                    is_upper,
                    origin: KeystrokeOrigin::Modifier(idx_a as u8),
                });
                let new_display = self.rebuild_display();
                let action = self.compute_action(&new_display, true);
                self.current_display = new_display;
                return Some(action);
            }

            self.raw_chars[idx_u] = ('ư', up_u);
            self.raw_chars[idx_a] = ('a', up_a);
            self.last_modifier = LastModifier::HornWPair {
                idx1: idx_u,
                orig1: 'u',
                idx2: idx_a,
                orig2: 'a',
            };
            self.keystrokes.push(TaggedKeystroke {
                ch: 'w',
                is_upper,
                origin: KeystrokeOrigin::Modifier(idx_a as u8),
            });

            let new_display = self.rebuild_display();
            let action = self.compute_action(&new_display, true);
            self.current_display = new_display;
            return Some(action);
        }

        // 4. Single vowel horn/breve ('u'->'ư', 'o'->'ơ', 'a'->'ă')
        for i in (0..self.raw_chars.len()).rev() {
            let (c, up) = self.raw_chars[i];
            let target = match c {
                'u' => Some('ư'),
                'o' => Some('ơ'),
                'a' => Some('ă'),
                _ => None,
            };
            if let Some(mod_c) = target {
                self.raw_chars[i] = (mod_c, up || is_upper);
                self.last_modifier = LastModifier::HornWSingle { idx: i, orig_char: c };
                self.keystrokes.push(TaggedKeystroke {
                    ch: 'w',
                    is_upper,
                    origin: KeystrokeOrigin::Modifier(i as u8),
                });
                let new_display = self.rebuild_display();
                let action = self.compute_action(&new_display, true);
                self.current_display = new_display;
                return Some(action);
            }
        }

        None
    }

    /// Find index pair of two adjacent vowels in raw_chars
    fn find_vowel_pair(&self, v1: char, v2: char) -> Option<(usize, usize)> {
        for i in 0..self.raw_chars.len().saturating_sub(1) {
            if self.raw_chars[i].0 == v1 && self.raw_chars[i + 1].0 == v2 {
                return Some((i, i + 1));
            }
        }
        None
    }

    /// Try applying or switching tone marks (Free Tone Marking)
    fn try_apply_tone(&mut self, target_tone: Tone) -> Option<EngineAction> {
        // If syllable has no vowels, do not treat as tone key (pass through as consonant)
        let has_vowel = self.raw_chars.iter().any(|&(c, _)| is_vowel_char(c));
        if !has_vowel {
            return None;
        }

        // Special handling for Tone::None ('z'):
        // Only treat 'z' as a tone-removal command if the syllable currently has a non-empty tone.
        // If tone is already None, return None so 'z' is emitted as a literal consonant.
        if target_tone == Tone::None {
            if self.tone == Tone::None {
                return None;
            }
            let removed_tone = self.tone;
            self.tone = Tone::None;
            self.last_modifier = LastModifier::ToneRemoved { removed_tone };
            self.keystrokes.push(TaggedKeystroke {
                ch: 'z',
                is_upper: false,
                origin: KeystrokeOrigin::Tone,
            });

            let new_display = self.rebuild_display();
            let action = self.compute_action(&new_display, true);
            self.current_display = new_display;
            return Some(action);
        }

        // UniKey rule: Stop consonants (c, ch, p, t) can ONLY take Acute ('s') or Dot ('j') tones in Vietnamese.
        // Grave ('f'), Hook ('r'), and Tilde ('x') are phonetically invalid on stop consonants.
        if (target_tone == Tone::Grave || target_tone == Tone::Hook || target_tone == Tone::Tilde)
            && self.ends_with_stop_consonant()
        {
            return None;
        }

        let tone_ch = match target_tone {
            Tone::Acute => 's',
            Tone::Grave => 'f',
            Tone::Hook => 'r',
            Tone::Tilde => 'x',
            Tone::Dot => 'j',
            Tone::None => 'z',
        };

        self.tone = target_tone;
        self.last_modifier = LastModifier::Tone(target_tone);
        self.keystrokes.push(TaggedKeystroke {
            ch: tone_ch,
            is_upper: false,
            origin: KeystrokeOrigin::Tone,
        });

        let new_display = self.rebuild_display();
        let action = self.compute_action(&new_display, true);
        self.current_display = new_display;
        Some(action)
    }

    /// Check if word buffer ends in Vietnamese stop consonants: c, ch, p, t
    fn ends_with_stop_consonant(&self) -> bool {
        let len = self.raw_chars.len();
        if len == 0 {
            return false;
        }

        // Check final 'ch'
        if len >= 2 && self.raw_chars[len - 2].0 == 'c' && self.raw_chars[len - 1].0 == 'h' {
            return self.raw_chars[..len - 2].iter().any(|&(c, _)| is_vowel_char(c));
        }

        // Check final 'c', 'p', 't'
        let last_c = self.raw_chars[len - 1].0;
        if last_c == 'c' || last_c == 'p' || last_c == 't' {
            return self.raw_chars[..len - 1].iter().any(|&(c, _)| is_vowel_char(c));
        }

        false
    }

    /// Rebuild display string from current `raw_chars` with `self.tone` applied
    fn rebuild_display(&self) -> String {
        self.build_syllable_with_tone(self.tone)
    }

    /// Build the full Vietnamese syllable with proper Tone Placement
    fn build_syllable_with_tone(&self, tone: Tone) -> String {
        if self.raw_chars.is_empty() {
            return String::new();
        }

        let mut chars: Vec<(char, bool)> = self.raw_chars.clone();

        if tone == Tone::None {
            // Strip any tones, assemble string
            return chars
                .iter()
                .map(|&(c, up)| {
                    let stripped = strip_tone_from_char(c);
                    if up { to_vietnamese_uppercase(stripped) } else { stripped }
                })
                .collect();
        }

        // 1. Identify initial consonant edge cases: 'qu' and 'gi'
        let mut vowel_start_idx = 0;
        let len = chars.len();

        if len >= 2 {
            let c0 = chars[0].0;
            let c1 = chars[1].0;

            // 'qu': 'u' is part of initial consonant cluster
            if (c0 == 'q' || c0 == 'Q') && (c1 == 'u' || c1 == 'U' || c1 == 'ư' || c1 == 'Ư') {
                vowel_start_idx = 2; // Vowels start AFTER 'qu'
            }
            // 'gi': if followed by another vowel, 'i' is part of initial consonant
            else if (c0 == 'g' || c0 == 'G') && (c1 == 'i' || c1 == 'I') {
                let has_another_vowel = chars[2..].iter().any(|&(c, _)| is_vowel_char(c));
                if has_another_vowel {
                    vowel_start_idx = 2; // Vowels start AFTER 'gi'
                } else {
                    vowel_start_idx = 1; // 'i' is the vowel!
                }
            }
        }

        // 2. Collect vowel indices in rhyme (stack-allocated buffer - zero heap allocation)
        let mut vowel_indices = [0usize; 8];
        let mut vowel_count = 0;
        for i in vowel_start_idx..chars.len() {
            if is_vowel_char(chars[i].0) && vowel_count < vowel_indices.len() {
                vowel_indices[vowel_count] = i;
                vowel_count += 1;
            }
        }
        let active_vowels = &vowel_indices[..vowel_count];

        if vowel_count == 0 {
            // No rhyming vowel found; assemble un-toned
            return chars
                .iter()
                .map(|&(c, up)| if up { to_vietnamese_uppercase(c) } else { c })
                .collect();
        }

        // 3. Determine target vowel index according to Standard Tone Placement Rules
        let target_idx = self.select_tone_vowel_index(&chars, active_vowels);

        // 4. Apply tone to target vowel, ensure all others have Tone::None
        for (i, item) in chars.iter_mut().enumerate() {
            if active_vowels.contains(&i) {
                let stripped = strip_tone_from_char(item.0);
                if i == target_idx {
                    item.0 = apply_tone_to_char(stripped, tone);
                } else {
                    item.0 = stripped;
                }
            }
        }

        // 5. Format casing
        chars
            .iter()
            .map(|&(c, up)| if up { to_vietnamese_uppercase(c) } else { c })
            .collect()
    }

    /// Select the vowel index that receives the tone mark based on Standard Vietnamese Orthography
    fn select_tone_vowel_index(&self, chars: &[(char, bool)], vowel_indices: &[usize]) -> usize {
        let count = vowel_indices.len();
        if count == 1 {
            return vowel_indices[0];
        }

        // Rule 1: Circumflex, horn, and breve priority (â, ă, ê, ô, ơ)
        // In UniKey: if (info.roofPos != -1) return info.roofPos;
        for &idx in vowel_indices {
            let c = chars[idx].0;
            if c == 'â' || c == 'ă' || c == 'ê' || c == 'ô' || c == 'ơ' {
                return idx;
            }
        }

        let last_vowel_idx = *vowel_indices.last().unwrap();
        let has_final_consonant = last_vowel_idx < chars.len() - 1;

        // Rule 2: If there is a final consonant (c, ch, m, n, ng, nh, p, t), tone goes on the LAST vowel
        if has_final_consonant {
            return last_vowel_idx;
        }

        // Rule 3: Open syllable with 2 vowels
        if count == 2 {
            let v1 = chars[vowel_indices[0]].0;
            let v2 = chars[vowel_indices[1]].0;

            // Diphthongs 'oa', 'oe', 'uy': tone on second vowel ('hoá', 'khoẻ', 'thuỷ', 'quý')
            if (v1 == 'o' && (v2 == 'a' || v2 == 'e')) || (v1 == 'u' && v2 == 'y') {
                return vowel_indices[1];
            }

            // Other open diphthongs ('ua', 'ưa', 'ia', 'ai', 'ao', 'au', 'ay', ...): tone on FIRST vowel ('sửa', 'mía', 'mùa', 'mái')
            return vowel_indices[0];
        }

        // Rule 4: Open syllable with 3 vowels ('iêu', 'yêu', 'oai', 'uôi', 'ươi', 'uya', 'uyê'): tone on MIDDLE vowel
        if count >= 3 {
            return vowel_indices[1];
        }

        vowel_indices[0]
    }

    /// Compute minimal delete_count and replacement string between current_display and new_display
    fn compute_action(&self, new_display: &str, is_transform: bool) -> EngineAction {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn type_word(word: &str) -> String {
        let mut engine = TelexEngine::new();
        let mut output = String::new();

        for ch in word.chars() {
            match engine.process_char(ch) {
                EngineAction::PassThrough => {
                    output.push(ch);
                }
                EngineAction::Transform { delete_count, replacement } => {
                    for _ in 0..delete_count {
                        output.pop();
                    }
                    output.push_str(&replacement);
                }
                EngineAction::Reset => {
                    output.push(ch);
                }
            }
        }
        output
    }

    #[test]
    fn test_required_cases_batch_1() {
        // 1. s+u+a+w+r -> sửa
        assert_eq!(type_word("suawr"), "sửa");
        // 2. w+w -> w
        assert_eq!(type_word("ww"), "w");
        // 3. u+w+w -> uw
        assert_eq!(type_word("uww"), "uw");
        // 4. t+r+u+o+n+g+w+f -> trường
        assert_eq!(type_word("truongwf"), "trường");
        // 5. n+g+u+o+i+w+f -> người
        assert_eq!(type_word("nguoiwf"), "người");
        // 6. q+u+a+r -> quả
        assert_eq!(type_word("quar"), "quả");
        // 7. g+i+a+f -> già
        assert_eq!(type_word("giaf"), "già");
        // 8. g+i+f -> gì
        assert_eq!(type_word("gif"), "gì");
        // 9. k+h+u+y+a -> khuya
        assert_eq!(type_word("khuya"), "khuya");
        // 10. n+g+u+y+e+n+e+x -> nguyễn
        assert_eq!(type_word("nguyenex"), "nguyễn");
        // 11. d+d+a+k+w+s -> đắk
        assert_eq!(type_word("ddakws"), "đắk");
        // 12. free-order typing (t+r+u+o+f+n+g+w -> trường)
        assert_eq!(type_word("truofngw"), "trường");
        // 13. tone-switching (a+s+f -> à)
        assert_eq!(type_word("asf"), "à");
        // 14. clear tone (a+s+z -> a)
        assert_eq!(type_word("asz"), "a");
        // 15. tone undo on repeat (a+s+s -> as)
        assert_eq!(type_word("ass"), "as");
    }

    #[test]
    fn test_circumflex_and_undo() {
        assert_eq!(type_word("aa"), "â");
        assert_eq!(type_word("aaa"), "aa");
        assert_eq!(type_word("ee"), "ê");
        assert_eq!(type_word("eee"), "ee");
        assert_eq!(type_word("oo"), "ô");
        assert_eq!(type_word("ooo"), "oo");
        assert_eq!(type_word("dd"), "đ");
        assert_eq!(type_word("ddd"), "dd");
        assert_eq!(type_word("aww"), "aw");
        assert_eq!(type_word("oww"), "ow");
    }

    #[test]
    fn test_real_vietnamese_syllables_batch_2() {
        // Words with final consonants (both standard and delayed modifier typing)
        assert_eq!(type_word("toans"), "toán");
        assert_eq!(type_word("hoangf"), "hoàng");
        assert_eq!(type_word("tuaanf"), "tuần");
        assert_eq!(type_word("tuanaf"), "tuần");
        assert_eq!(type_word("tieengs"), "tiếng");
        assert_eq!(type_word("tienges"), "tiếng");
        assert_eq!(type_word("cuoois"), "cuối");
        assert_eq!(type_word("cuoios"), "cuối");
        assert_eq!(type_word("hieeur"), "hiểu");
        assert_eq!(type_word("hieuer"), "hiểu");
        assert_eq!(type_word("ngoaif"), "ngoài");
        assert_eq!(type_word("tuoiw"), "tươi");
        assert_eq!(type_word("tuoiwf"), "tười");
        assert_eq!(type_word("duyeetj"), "duyệt");
        assert_eq!(type_word("duyetej"), "duyệt");
        assert_eq!(type_word("luaanj"), "luận");
        assert_eq!(type_word("vieetj"), "việt");
        assert_eq!(type_word("vietej"), "việt");
    }

    #[test]
    fn test_real_vietnamese_syllables_batch_3() {
        // Open syllables
        assert_eq!(type_word("mais"), "mái");
        assert_eq!(type_word("muaf"), "mùa");
        assert_eq!(type_word("mias"), "mía");
        assert_eq!(type_word("thuyr"), "thuỷ");
        assert_eq!(type_word("hoas"), "hoá");
        assert_eq!(type_word("khoer"), "khoẻ");
        assert_eq!(type_word("quys"), "quý");
        assert_eq!(type_word("quocos"), "quốc");
        assert_eq!(type_word("ruouwj"), "rượu");
        assert_eq!(type_word("huouw"), "hươu");
        assert_eq!(type_word("cuawr"), "cửa");
        assert_eq!(type_word("muaw"), "mưa");
        assert_eq!(type_word("bayr"), "bảy");
        assert_eq!(type_word("bayar"), "bẩy");
        assert_eq!(type_word("chows"), "chớ");
        assert_eq!(type_word("bucws"), "bức");
        assert_eq!(type_word("xuongw"), "xương");
        assert_eq!(type_word("thuowr"), "thuở");
        assert_eq!(type_word("ddawngs"), "đắng");
    }

    #[test]
    fn test_case_preservation() {
        assert_eq!(type_word("Truongwf"), "Trường");
        assert_eq!(type_word("DDAKWS"), "ĐẮK");
        assert_eq!(type_word("VIEETJ"), "VIỆT");
        assert_eq!(type_word("VIETEJ"), "VIỆT");
        assert_eq!(type_word("NAM"), "NAM");
        assert_eq!(type_word("QUAR"), "QUẢ");
        assert_eq!(type_word("GIAF"), "GIÀ");
    }

    #[test]
    fn test_unikey_synced_edge_cases() {
        // 1. 'qu' + 'w' edge cases from UniKey (u in qu is consonant, not part of compound vowel)
        assert_eq!(type_word("quawngs"), "quắng");
        assert_eq!(type_word("quawngj"), "quặng");
        assert_eq!(type_word("quawts"), "quắt");
        assert_eq!(type_word("quowr"), "quở");

        // 2. 'gi' edge cases from UniKey cs_gi and cs_gin
        assert_eq!(type_word("ginf"), "gìn");
        assert_eq!(type_word("gieengs"), "giếng");
        assert_eq!(type_word("gienges"), "giếng");
        assert_eq!(type_word("giuax"), "giũa");
        assert_eq!(type_word("giuawx"), "giữa");

        // 3. 'oă' diphthong
        assert_eq!(type_word("hoawcj"), "hoặc");
        assert_eq!(type_word("thoawts"), "thoắt");

        // 4. Circumflex priority on 'â' (roofPos in UniKey)
        assert_eq!(type_word("cauf"), "càu"); // cau mày -> càu nhàu
        assert_eq!(type_word("caauf"), "cầu"); // cây cầu
        assert_eq!(type_word("cayf"), "cày"); // cày ruộng
        assert_eq!(type_word("caayf"), "cầy"); // con cầy
        assert_eq!(type_word("khuaays"), "khuấy"); // khuấy nước

        // 5. 'uyê' triphthong tone placement on 'ê'
        assert_eq!(type_word("chuyeens"), "chuyến");
        assert_eq!(type_word("chuyenes"), "chuyến");
        assert_eq!(type_word("truyeenj"), "truyện");
        assert_eq!(type_word("truyenej"), "truyện");

        // 6. English words with 'w' after 'e'/'i' preserved
        assert_eq!(type_word("new"), "new");
        assert_eq!(type_word("view"), "view");

        // 7. Stop consonant (c, ch, p, t) tone rule from UniKey:
        // Suffixes c, ch, p, t do not allow Grave (`), Hook (?), Tilde (~)
        assert_eq!(type_word("catf"), "catf");
        assert_eq!(type_word("batf"), "batf");
        assert_eq!(type_word("cats"), "cát");
        assert_eq!(type_word("bats"), "bát");
        assert_eq!(type_word("batj"), "bạt");
    }

    #[test]
    fn test_mid_word_repair() {
        let mut engine = TelexEngine::new();
        let mut output = String::new();

        // 1. Type "ddesn" -> "đén"
        for ch in "ddesn".chars() {
            match engine.process_char(ch) {
                EngineAction::PassThrough => output.push(ch),
                EngineAction::Transform { delete_count, replacement } => {
                    for _ in 0..delete_count { output.pop(); }
                    output.push_str(&replacement);
                }
                EngineAction::Reset => output.push(ch),
            }
        }
        assert_eq!(output, "đén");

        // 2. Physical Backspace deletes 'n' on screen
        output.pop();
        engine.backspace();
        assert_eq!(output, "đé");
        assert_eq!(engine.current_display, "đé");

        // 3. Type "en" -> transforms "đé" -> "đế" -> "đến"
        for ch in "en".chars() {
            match engine.process_char(ch) {
                EngineAction::PassThrough => output.push(ch),
                EngineAction::Transform { delete_count, replacement } => {
                    for _ in 0..delete_count { output.pop(); }
                    output.push_str(&replacement);
                }
                EngineAction::Reset => output.push(ch),
            }
        }
        assert_eq!(output, "đến");
    }

    #[test]
    fn test_cross_space_restoration() {
        let mut engine = TelexEngine::new();
        let mut output = String::new();

        // 1. Type "hoaf" -> "hoà"
        for ch in "hoaf".chars() {
            match engine.process_char(ch) {
                EngineAction::PassThrough => output.push(ch),
                EngineAction::Transform { delete_count, replacement } => {
                    for _ in 0..delete_count { output.pop(); }
                    output.push_str(&replacement);
                }
                EngineAction::Reset => output.push(ch),
            }
        }
        assert_eq!(output, "hoà");

        // 2. Space commits "hoà" to history
        match engine.process_char(' ') {
            EngineAction::PassThrough => output.push(' '),
            EngineAction::Transform { delete_count, replacement } => {
                for _ in 0..delete_count { output.pop(); }
                output.push_str(&replacement);
            }
            EngineAction::Reset => output.push(' '),
        }
        assert_eq!(output, "hoà ");
        assert_eq!(engine.history.len(), 1);

        // 3. Physical Backspace deletes Space on screen and restores "hoà" into active buffer
        output.pop();
        engine.backspace();
        assert_eq!(output, "hoà");
        assert_eq!(engine.current_display, "hoà");
        assert!(engine.history.is_empty());

        // 4. Type 's' switches tone grave -> acute -> "hoá"
        match engine.process_char('s') {
            EngineAction::PassThrough => output.push('s'),
            EngineAction::Transform { delete_count, replacement } => {
                for _ in 0..delete_count { output.pop(); }
                output.push_str(&replacement);
            }
            EngineAction::Reset => output.push('s'),
        }
        assert_eq!(output, "hoá");
    }

    #[test]
    fn test_desync_hard_reset() {
        let mut engine = TelexEngine::new();
        engine.process_char('h');
        engine.process_char('o');
        engine.process_char('a');
        engine.process_char('f');
        assert_eq!(engine.current_display, "hoà");

        // Commit to history via space
        engine.process_char(' ');
        assert_eq!(engine.history.len(), 1);
        assert!(engine.raw_chars.is_empty());

        // Type another word
        engine.process_char('t');
        engine.process_char('e');
        engine.process_char('e');
        assert_eq!(engine.current_display, "tê");

        // hard_reset wipes BOTH active buffer AND history stack
        engine.hard_reset();
        assert!(engine.raw_chars.is_empty());
        assert_eq!(engine.tone, Tone::None);
        assert!(engine.current_display.is_empty());
        assert!(engine.history.is_empty());
    }

    #[test]
    fn test_word_history_cap_at_8() {
        let mut engine = TelexEngine::new();
        for i in 0..12 {
            engine.process_char(('a' as u8 + i) as char);
            engine.process_char(' ');
        }
        assert_eq!(engine.history.len(), 8);
    }

    fn assert_clean_nfc_word(typed: &str, expected: &str) {
        let result = type_word(typed);
        assert_eq!(result, expected, "Failed typing word: {}", typed);
        assert!(!result.contains(' '), "Word contains stray space: {}", result);
        for ch in result.chars() {
            let code = ch as u32;
            assert!(
                code != 0x200B && code != 0x200C && code != 0x200D && code != 0x2060 && code != 0xFEFF,
                "Result contains invisible zero-width character U+{:04X}: {}", code, result
            );
            assert!(
                !(0x0300..=0x036F).contains(&code),
                "Result contains decomposed combining mark U+{:04X}: {}", code, result
            );
        }
    }

    fn assert_clean_nfc_sentence(typed_sentence: &str, expected_sentence: &str) {
        let result = type_word(typed_sentence);
        assert_eq!(result, expected_sentence, "Failed typing sentence: {}", typed_sentence);
        for ch in result.chars() {
            let code = ch as u32;
            assert!(
                code != 0x200B && code != 0x200C && code != 0x200D && code != 0x2060 && code != 0xFEFF,
                "Sentence contains invisible zero-width character U+{:04X}: {}", code, result
            );
            assert!(
                !(0x0300..=0x036F).contains(&code),
                "Sentence contains decomposed combining mark U+{:04X}: {}", code, result
            );
        }
    }

    #[test]
    fn test_nfc_and_token_cleanliness_corpus() {
        // Individual required and core Vietnamese words
        assert_clean_nfc_word("vieetj", "việt");
        assert_clean_nfc_word("truongwf", "trường");
        assert_clean_nfc_word("nguoiwf", "người");
        assert_clean_nfc_word("suawr", "sửa");
        assert_clean_nfc_word("quawng", "quăng");
        assert_clean_nfc_word("giuawx", "giữa");
        assert_clean_nfc_word("hoaf", "hoà");
        assert_clean_nfc_word("thuyr", "thuỷ");
        assert_clean_nfc_word("khoer", "khoẻ");
        assert_clean_nfc_word("quocos", "quốc");
        assert_clean_nfc_word("ruouwj", "rượu");
        assert_clean_nfc_word("chuyeens", "chuyến");
        assert_clean_nfc_word("nguyenex", "nguyễn");
        assert_clean_nfc_word("tieengs", "tiếng");
        assert_clean_nfc_word("nhanh", "nhanh");
        assert_clean_nfc_word("nhejn", "nhẹn");
        assert_clean_nfc_word("nheejn", "nhện");
        assert_clean_nfc_word("ddas", "đá");
        assert_clean_nfc_word("monf", "mòn");
        assert_clean_nfc_word("hanhj", "hạnh");
        assert_clean_nfc_word("phusc", "phúc");
        assert_clean_nfc_word("ddoocj", "độc");
        assert_clean_nfc_word("laapj", "lập");
        assert_clean_nfc_word("tuwj", "tự");
        assert_clean_nfc_word("do", "do");

        // Broad corpus sentences
        assert_clean_nfc_sentence(
            "coongj hoaf xax hooij chur nghiax vieetj nam",
            "cộng hoà xã hội chủ nghĩa việt nam",
        );
        assert_clean_nfc_sentence(
            "ddoocj laapj - tuwj do - hanhj phusc",
            "độc lập - tự do - hạnh phúc",
        );
        assert_clean_nfc_sentence(
            "truowngf sa, hoangf sa laf cuar vieetj nam",
            "trường sa, hoàng sa là của việt nam",
        );
        assert_clean_nfc_sentence(
            "nuowcs chayr ddas monf",
            "nước chảy đá mòn",
        );
        assert_clean_nfc_sentence(
            "awn quar nhows ker troongf caay",
            "ăn quả nhớ kẻ trồng cây",
        );
    }

    #[test]
    fn test_telex_z_specification() {
        // 1. Tone removal only when tone exists:
        assert_eq!(type_word("raz"), "raz");
        assert_eq!(type_word("RAZ"), "RAZ");
        assert_eq!(type_word("siz"), "siz");
        assert_eq!(type_word("quiz"), "quiz");
        assert_eq!(type_word("zoo"), "zoo");

        // 2. English words with literal 'z' do not trigger retroactive Telex transforms:
        assert_eq!(type_word("razer"), "razer");
        assert_eq!(type_word("azure"), "azure");
        assert_eq!(type_word("size"), "size");
        assert_eq!(type_word("crazy"), "crazy");
        assert_eq!(type_word("frozen"), "frozen");
        assert_eq!(type_word("pizza"), "pizza");
        assert_eq!(type_word("buzz"), "buzz");

        // 3. Valid tone removal:
        assert_eq!(type_word("rasz"), "ra");
        assert_eq!(type_word("toasz"), "toa");

        // 4. Double-z undo:
        assert_eq!(type_word("raszz"), "ráz");
        assert_eq!(type_word("toaszz"), "toáz");
    }

    #[test]
    fn test_telex_z_backspace() {
        let mut engine = TelexEngine::new();
        let mut output = String::new();

        // Type "raz"
        for ch in "raz".chars() {
            match engine.process_char(ch) {
                EngineAction::PassThrough => output.push(ch),
                EngineAction::Transform { delete_count, replacement } => {
                    for _ in 0..delete_count { output.pop(); }
                    output.push_str(&replacement);
                }
                EngineAction::Reset => output.push(ch),
            }
        }
        assert_eq!(output, "raz");
        assert_eq!(engine.current_display, "raz");

        // Press Backspace: "raz" + Backspace -> "ra"
        engine.backspace();
        output.pop();
        assert_eq!(engine.current_display, "ra");
        assert_eq!(output, "ra");

        // Subsequent typing after backspacing 'z' resumes normal Vietnamese transforms:
        // "ra" + 's' -> "rá"
        match engine.process_char('s') {
            EngineAction::PassThrough => output.push('s'),
            EngineAction::Transform { delete_count, replacement } => {
                for _ in 0..delete_count { output.pop(); }
                output.push_str(&replacement);
            }
            EngineAction::Reset => output.push('s'),
        }
        assert_eq!(output, "rá");
        assert_eq!(engine.current_display, "rá");
    }

    #[test]
    fn test_smart_english_foreign_initials() {
        // Foreign single initials
        assert_eq!(type_word("fix"), "fix");
        assert_eq!(type_word("file"), "file");
        assert_eq!(type_word("format"), "format");
        assert_eq!(type_word("json"), "json");
        assert_eq!(type_word("java"), "java");
        assert_eq!(type_word("zero"), "zero");

        // Foreign 2-letter and 3-letter initial clusters
        assert_eq!(type_word("class"), "class");
        assert_eq!(type_word("clear"), "clear");
        assert_eq!(type_word("client"), "client");
        assert_eq!(type_word("print"), "print");
        assert_eq!(type_word("process"), "process");
        assert_eq!(type_word("project"), "project");
        assert_eq!(type_word("program"), "program");
        assert_eq!(type_word("smart"), "smart");
        assert_eq!(type_word("small"), "small");
        assert_eq!(type_word("smile"), "smile");
        assert_eq!(type_word("string"), "string");
        assert_eq!(type_word("struct"), "struct");
        assert_eq!(type_word("switch"), "switch");
        assert_eq!(type_word("swap"), "swap");
        assert_eq!(type_word("flag"), "flag");
        assert_eq!(type_word("from"), "from");
        assert_eq!(type_word("free"), "free");
        assert_eq!(type_word("drop"), "drop");
        assert_eq!(type_word("drive"), "drive");
        assert_eq!(type_word("browser"), "browser");
        assert_eq!(type_word("break"), "break");
        assert_eq!(type_word("global"), "global");
        assert_eq!(type_word("group"), "group");
        assert_eq!(type_word("scale"), "scale");
        assert_eq!(type_word("scope"), "scope");
        assert_eq!(type_word("scan"), "scan");
        assert_eq!(type_word("skip"), "skip");
        assert_eq!(type_word("sleep"), "sleep");
        assert_eq!(type_word("space"), "space");
        assert_eq!(type_word("split"), "split");
        assert_eq!(type_word("spring"), "spring");
        assert_eq!(type_word("write"), "write");
        assert_eq!(type_word("white"), "white");
        assert_eq!(type_word("what"), "what");
    }

    #[test]
    fn test_smart_english_vcv_retroactive_rollback() {
        // Words that start like Vietnamese vowels/tones but turn out to be English (V-C-V pattern)
        assert_eq!(type_word("case"), "case");
        assert_eq!(type_word("more"), "more");
        assert_eq!(type_word("data"), "data");
        assert_eq!(type_word("code"), "code");
        assert_eq!(type_word("time"), "time");
        assert_eq!(type_word("name"), "name");
        assert_eq!(type_word("home"), "home");
        assert_eq!(type_word("some"), "some");
        assert_eq!(type_word("make"), "make");
        assert_eq!(type_word("safe"), "safe");
        assert_eq!(type_word("page"), "page");
        assert_eq!(type_word("line"), "line");
        assert_eq!(type_word("user"), "user");
        assert_eq!(type_word("rule"), "rule");
        assert_eq!(type_word("type"), "type");
        assert_eq!(type_word("auto"), "auto");
        assert_eq!(type_word("menu"), "menu");
        assert_eq!(type_word("unit"), "unit");
        assert_eq!(type_word("edit"), "edit");
        assert_eq!(type_word("open"), "open");
    }

    #[test]
    fn test_smart_english_invalid_final_consonants() {
        // Words ending in invalid single consonants
        assert_eq!(type_word("build"), "build");
        assert_eq!(type_word("bug"), "bug");
        assert_eq!(type_word("web"), "web");
        assert_eq!(type_word("dev"), "dev");
        assert_eq!(type_word("cool"), "cool");
        assert_eq!(type_word("real"), "real");
        assert_eq!(type_word("club"), "club");

        // Words ending in invalid consonant clusters
        assert_eq!(type_word("post"), "post");
        assert_eq!(type_word("test"), "test");
        assert_eq!(type_word("cost"), "cost");
        assert_eq!(type_word("list"), "list");
        assert_eq!(type_word("must"), "must");
        assert_eq!(type_word("best"), "best");
        assert_eq!(type_word("last"), "last");
        assert_eq!(type_word("rest"), "rest");
        assert_eq!(type_word("check"), "check");
        assert_eq!(type_word("back"), "back");
        assert_eq!(type_word("and"), "and");
        assert_eq!(type_word("end"), "end");
        assert_eq!(type_word("send"), "send");
        assert_eq!(type_word("card"), "card");
        assert_eq!(type_word("hard"), "hard");
        assert_eq!(type_word("react"), "react");
        assert_eq!(type_word("text"), "text");
        assert_eq!(type_word("next"), "next");
    }

    #[test]
    fn test_smart_english_vietnamese_contrast_preserved() {
        // Vietnamese words typed with standard tone keys at the end
        assert_eq!(type_word("cats"), "cát");
        assert_eq!(type_word("bats"), "bát");
        assert_eq!(type_word("batj"), "bạt");
        assert_eq!(type_word("cots"), "cót");
        assert_eq!(type_word("tets"), "tét");
        assert_eq!(type_word("lats"), "lát");
        assert_eq!(type_word("lits"), "lít");
        assert_eq!(type_word("bets"), "bét");
        assert_eq!(type_word("rets"), "rét");
        assert_eq!(type_word("ddakws"), "đắk");
        assert_eq!(type_word("thichs"), "thích");
        assert_eq!(type_word("banhs"), "bánh");
        assert_eq!(type_word("bungj"), "bụng");
    }

    #[test]
    fn test_smart_english_camel_and_pascal_case() {
        assert_eq!(type_word("isOmnibox"), "isOmnibox");
        assert_eq!(type_word("userId"), "userId");
        assert_eq!(type_word("getData"), "getData");
        assert_eq!(type_word("PascalCase"), "PascalCase");
        assert_eq!(type_word("firstName"), "firstName");
        assert_eq!(type_word("xmlHttpRequest"), "xmlHttpRequest");
    }

    #[test]
    fn test_smart_english_backspace_handling() {
        let mut engine = TelexEngine::new();
        let mut output = String::new();

        // 1. Type "case" -> should be "case"
        for ch in "case".chars() {
            match engine.process_char(ch) {
                EngineAction::PassThrough => output.push(ch),
                EngineAction::Transform { delete_count, replacement } => {
                    for _ in 0..delete_count { output.pop(); }
                    output.push_str(&replacement);
                }
                EngineAction::Reset => output.push(ch),
            }
        }
        assert_eq!(output, "case");
        assert_eq!(engine.current_display, "case");
        assert!(engine.is_non_vietnamese);

        // 2. Press Backspace -> "case" becomes "cas"
        output.pop();
        engine.backspace();
        assert_eq!(output, "cas");
        assert_eq!(engine.current_display, "cas");

        // 3. Press Backspace again -> "cas" becomes "ca"
        output.pop();
        engine.backspace();
        assert_eq!(output, "ca");
        assert_eq!(engine.current_display, "ca");
        assert!(!engine.is_non_vietnamese); // Re-evaluated to valid Vietnamese!

        // 4. Type 's' -> "ca" + 's' transforms to "cá"!
        match engine.process_char('s') {
            EngineAction::PassThrough => output.push('s'),
            EngineAction::Transform { delete_count, replacement } => {
                for _ in 0..delete_count { output.pop(); }
                output.push_str(&replacement);
            }
            EngineAction::Reset => output.push('s'),
        }
        assert_eq!(output, "cá");
        assert_eq!(engine.current_display, "cá");
    }

    #[test]
    fn test_compute_action_prefix_logic() {
        let mut engine = TelexEngine::new();
        engine.current_display = "vi".to_string();

        // 1 char append without transform -> PassThrough
        assert_eq!(engine.compute_action("vie", false), EngineAction::PassThrough);

        // Transformation with multi-byte unicode
        engine.current_display = "viet".to_string();
        let action = engine.compute_action("việt", true);
        match action {
            EngineAction::Transform { delete_count, replacement } => {
                assert_eq!(delete_count, 2);
                assert_eq!(replacement, "ệt");
            }
            _ => panic!("Expected Transform"),
        }

        // Exact match without transform -> PassThrough
        assert_eq!(engine.compute_action("viet", false), EngineAction::PassThrough);
    }

    #[test]
    fn test_undo_then_rollback_all_modifiers() {
        // Horn standalone
        assert_eq!(type_word("wwanna"), "wanna");
        assert_eq!(type_word("wweek"), "week");
        assert_eq!(type_word("wwest"), "west");
        assert_eq!(type_word("wwall"), "wall");

        // Initial literal 'w' foreign-consonant protection after undo
        assert_eq!(type_word("wwas"), "was");
        assert_eq!(type_word("wwar"), "war");
        assert_eq!(type_word("wword"), "word");
        assert_eq!(type_word("wworld"), "world");

        // Circumflex undo
        assert_eq!(type_word("boook"), "book");
        assert_eq!(type_word("goood"), "good");
        assert_eq!(type_word("booot"), "boot");
        assert_eq!(type_word("seeed"), "seed");
        assert_eq!(type_word("keeep"), "keep");
        assert_eq!(type_word("deeep"), "deep");

        // Horn single / pair undo
        assert_eq!(type_word("owwl"), "owl");
        assert_eq!(type_word("owwner"), "owner");
        assert_eq!(type_word("awwesome"), "awesome");
        assert_eq!(type_word("awwful"), "awful");

        // Stroke-D undo
        assert_eq!(type_word("ddday"), "dday");
        assert_eq!(type_word("dddanger"), "ddanger");

        // Tone key undo
        assert_eq!(type_word("assk"), "ask");
        assert_eq!(type_word("passt"), "past");
        assert_eq!(type_word("passs"), "pass");
        assert_eq!(type_word("offfice"), "office");
        assert_eq!(type_word("errror"), "error");
        assert_eq!(type_word("taxxi"), "taxi");
        assert_eq!(type_word("taxx"), "tax");
    }

    #[test]
    fn test_backspace_ghost_keystrokes_and_alignment() {
        let mut engine = TelexEngine::new();
        let mut output = String::new();

        let type_str = |eng: &mut TelexEngine, out: &mut String, s: &str| {
            for ch in s.chars() {
                match eng.process_char(ch) {
                    EngineAction::PassThrough => out.push(ch),
                    EngineAction::Transform { delete_count, replacement } => {
                        for _ in 0..delete_count { out.pop(); }
                        out.push_str(&replacement);
                    }
                    EngineAction::Reset => out.push(ch),
                }
            }
        };

        let press_bs = |eng: &mut TelexEngine, out: &mut String| {
            out.pop();
            eng.backspace();
        };

        // 1. dd -> đ -> BS -> like -> like (no dlike ghost)
        type_str(&mut engine, &mut output, "dd");
        assert_eq!(output, "đ");
        press_bs(&mut engine, &mut output);
        assert_eq!(output, "");
        assert!(engine.raw_chars.is_empty());
        assert!(engine.keystrokes.is_empty());
        type_str(&mut engine, &mut output, "like");
        assert_eq!(output, "like");

        // 2. aa -> â -> BS -> time -> time (no atime ghost)
        engine.reset(); output.clear();
        type_str(&mut engine, &mut output, "aa");
        assert_eq!(output, "â");
        press_bs(&mut engine, &mut output);
        assert_eq!(output, "");
        assert!(engine.raw_chars.is_empty());
        assert!(engine.keystrokes.is_empty());
        type_str(&mut engine, &mut output, "time");
        assert_eq!(output, "time");

        // 3. cas -> cá -> BS -> ode -> code (no caode ghost)
        engine.reset(); output.clear();
        type_str(&mut engine, &mut output, "cas");
        assert_eq!(output, "cá");
        press_bs(&mut engine, &mut output);
        assert_eq!(output, "c");
        type_str(&mut engine, &mut output, "ode");
        assert_eq!(output, "code");

        // 4. toans -> toán -> BS -> d -> toad (no toand resurrection)
        engine.reset(); output.clear();
        type_str(&mut engine, &mut output, "toans");
        assert_eq!(output, "toán");
        press_bs(&mut engine, &mut output);
        assert_eq!(output, "toá");
        type_str(&mut engine, &mut output, "d");
        assert_eq!(output, "toasd");
    }

    #[test]
    fn test_state_sync_deterministic_fuzz() {
        // Deterministic linear-congruential generator for reproducible fuzz testing
        let mut seed: u64 = 0xDEADBEEFCAFE;
        let mut next_rand = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 32) as u32
        };

        let alphabet = ['a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j', 'k', 'l', 'm', 'n', 'o', 'p', 'q', 'r', 's', 't', 'u', 'v', 'w', 'x', 'y', 'z'];

        for _ in 0..100 {
            let mut engine = TelexEngine::new();
            let mut output = String::new();

            for _ in 0..50 {
                let op = next_rand() % 4;
                if op == 0 && !output.is_empty() {
                    output.pop();
                    engine.backspace();
                } else {
                    let ch = alphabet[(next_rand() as usize) % alphabet.len()];
                    match engine.process_char(ch) {
                        EngineAction::PassThrough => output.push(ch),
                        EngineAction::Transform { delete_count, replacement } => {
                            for _ in 0..delete_count.min(output.len()) { output.pop(); }
                            output.push_str(&replacement);
                        }
                        EngineAction::Reset => {
                            output.clear();
                        }
                    }
                }

                // Invariant: If raw_chars is empty, keystrokes MUST be empty (no ghost keys)
                if engine.raw_chars.is_empty() {
                    assert!(engine.keystrokes.is_empty(), "Ghost keystrokes detected when raw_chars is empty!");
                    assert_eq!(engine.tone, Tone::None);
                }
            }
        }
    }
}
