//! Smart English & Foreign Syllable Detector.
//!
//! Evaluates word buffers against Vietnamese orthographic constraints:
//! - Literal 'z' / 'Z' detection
//! - camelCase / PascalCase heuristic
//! - Foreign initial consonants ('f', 'j', 'z', 'w', and invalid consonant clusters)
//! - V-C-V monosyllabic violation (e.g. 'code', 'data', 'time')
//! - Stop consonant tone incompatibilities
//! - English '-st' and '-xt' word finals
//! - Invalid final consonants

use super::history::{LastModifier, TaggedKeystroke};
use super::syllable::{ends_with_stop_consonant, rhyme_vowel_start};
use super::unicode_map::{is_vowel_char, strip_tone_from_char, Tone};

/// Collect up to 4 tone-stripped rhyme vowels on the stack (zero heap allocation).
#[inline]
fn extract_rhyme_vowels(raw_chars: &[(char, bool)]) -> ([char; 4], usize) {
    let mut vowels = ['\0'; 4];
    let mut count = 0;
    let start = rhyme_vowel_start(raw_chars);
    for &(c, _) in &raw_chars[start..] {
        if is_vowel_char(c) {
            if count < vowels.len() {
                vowels[count] = strip_tone_from_char(c);
            }
            count += 1;
        }
    }
    (vowels, count)
}

/// Check if rhyme vowels form a valid Vietnamese cluster when typed after a tone mark
/// (supports free-tone typing like 'casi' -> 'cái', 'tufy' -> 'tuỳ', 'khore' -> 'khoẻ',
/// while rejecting English collisions like 'case', 'more', 'lose', 'use', 'rise', 'busy', 'bury').
#[inline]
fn is_valid_post_tone_vowels(raw_chars: &[(char, bool)], v: &[char]) -> bool {
    match v.len() {
        // Allow tone typed right after 'qu'/'gi' before the single rhyme vowel (e.g. 'q-u-s-y' -> 'quý', 'g-i-s-a' -> 'giá')
        1 => rhyme_vowel_start(raw_chars) == 2,
        2 => {
            matches!(
                (v[0], v[1]),
                ('a', 'i' | 'o' | 'u' | 'y')
                    | ('â', 'u' | 'y')
                    | ('e', 'o')
                    | ('ê', 'u')
                    | ('i', 'a' | 'ê' | 'u')
                    | ('o', 'a' | 'ă' | 'i')
                    | ('ô', 'i')
                    | ('ơ', 'i')
                    | ('u', 'a' | 'â' | 'ê' | 'i' | 'ô')
                    | ('ư', 'a' | 'i' | 'ơ' | 'u')
                    | ('y', 'ê')
            ) || (v[0] == 'u' && v[1] == 'y' && raw_chars[0].0 != 'b')
                // Allow 'oe' post-tone only after initials that never form English -ore/-ose words
                || (v[0] == 'o'
                    && v[1] == 'e'
                    && (raw_chars[0].0 == 'x'
                        || (raw_chars.len() >= 3
                            && matches!(
                                (raw_chars[0].0, raw_chars[1].0),
                                ('k', 'h') | ('n', 'h') | ('n', 'g')
                            ))))
        }
        3 => matches!(
            (v[0], v[1], v[2]),
            ('i', 'ê', 'u')
                | ('y', 'ê', 'u')
                | ('o', 'a', 'i' | 'y')
                | ('u', 'ô', 'i')
                | ('ư', 'ơ', 'i' | 'u')
                | ('u', 'y', 'ê')
        ),
        _ => false,
    }
}

/// Diphthongs/triphthongs ending in semivowels -i/-y/-u/-o (except 'uy' and pre-transform 'uo') cannot take a final consonant.
#[inline]
fn is_open_only_vowel_cluster(v: &[char]) -> bool {
    match v.len() {
        2 => matches!(
            (v[0], v[1]),
            ('a' | 'o' | 'ô' | 'ơ' | 'u' | 'ư', 'i')
                | ('a' | 'â', 'y')
                | ('a' | 'â' | 'ê' | 'i' | 'ư', 'u')
                | ('a' | 'e', 'o')
        ),
        3 => matches!(
            (v[0], v[1], v[2]),
            ('o', 'a', 'i' | 'y')
                | ('u', 'ô', 'i')
                | ('ư', 'ơ', 'i' | 'u')
                | ('i' | 'y', 'ê', 'u')
        ),
        _ => false,
    }
}

/// Check if current word contains a literal 'z' / 'Z'.
/// Because 'z' is not part of the Vietnamese alphabet, any word containing 'z'
/// is treated as non-Vietnamese (English / foreign / raw).
#[inline]
pub fn has_literal_z(raw_chars: &[(char, bool)]) -> bool {
    raw_chars.iter().any(|&(c, _)| c == 'z' || c == 'Z')
}

/// Check if keystrokes represent camelCase or PascalCase
/// (an uppercase letter appearing after at least one lowercase letter).
#[inline]
pub fn has_camel_or_pascal_case(keystrokes: &[TaggedKeystroke]) -> bool {
    let mut seen_lower = false;
    for k in keystrokes {
        if !k.is_upper {
            seen_lower = true;
        } else if seen_lower {
            return true;
        }
    }
    false
}

/// Check if word starts with foreign initial consonants:
/// - Single invalid consonants: 'f', 'j', 'z', 'w'
/// - Invalid 2-letter clusters: anything other than ch, gh, gi, kh, nh, ng, ph, qu, th, tr, dd
/// - Invalid 3-letter clusters: anything other than ngh
/// - 4+ initial consonants
#[inline]
pub fn has_foreign_initial_consonants(raw_chars: &[(char, bool)]) -> bool {
    let initial_len = match raw_chars.iter().position(|&(c, _)| is_vowel_char(c)) {
        Some(pos) => pos,
        None => raw_chars.len(),
    };

    match initial_len {
        0 => false,
        1 => matches!(raw_chars[0].0, 'f' | 'j' | 'z' | 'w'),
        2 => !matches!(
            (raw_chars[0].0, raw_chars[1].0),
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
        3 => (raw_chars[0].0, raw_chars[1].0, raw_chars[2].0) != ('n', 'g', 'h'),
        _ => true,
    }
}

/// Check if active syllable buffer violates Vietnamese syllable structure:
/// 1. Tone followed by a vowel (e.g. 'cá' + 'e' -> 'case', 'mỏ' + 'e' -> 'more', 'sà' + 'e' -> 'safe')
/// 2. English '-st' and '-xt' endings in keystrokes (e.g. 'post', 'test', 'cost', 'list', 'must', 'best', 'last', 'rest', 'text', 'next')
/// 3. Stop consonants with Grave, Hook, or Tilde (phonetically invalid in Vietnamese)
/// 4. V-C-V pattern in raw_chars (monosyllabic violation: vowel after post-vowel consonant)
/// 5. Invalid final consonants or consonant clusters in raw_chars
pub fn has_invalid_syllable_structure(
    raw_chars: &[(char, bool)],
    keystrokes: &[TaggedKeystroke],
    tone: Tone,
    last_modifier: LastModifier,
) -> bool {
    if raw_chars.is_empty() {
        return false;
    }

    let (rhyme_vowels, vowel_count) = extract_rhyme_vowels(raw_chars);

    // 1. Check if a tone is active and a vowel was just typed (e.g. 'cá' + 'e' -> 'case', 'mỏ' + 'e' -> 'more', 'sà' + 'e' -> 'safe')
    // Exception: circumflex modifier on identical vowel (e.g. 'đé' + 'e' -> 'đế'),
    // and valid Vietnamese vowel clusters typed with free-tone order (e.g. 'cá' + 'i' -> 'cái').
    if tone != Tone::None && !matches!(last_modifier, LastModifier::Circumflex { .. }) {
        if let Some(last_k) = keystrokes.last() {
            if is_vowel_char(last_k.ch)
                && (vowel_count > rhyme_vowels.len()
                    || !is_valid_post_tone_vowels(raw_chars, &rhyme_vowels[..vowel_count]))
            {
                return true;
            }
        }
    }

    // 2. Check English '-st' and '-xt' endings in keystrokes
    // e.g. 'post', 'test', 'cost', 'list', 'must', 'best', 'last', 'rest', 'text', 'next'
    if keystrokes.len() >= 3 {
        let len = keystrokes.len();
        let c_prev = keystrokes[len - 2].ch;
        let c_last = keystrokes[len - 1].ch;
        if (c_prev == 's' || c_prev == 'x') && c_last == 't' {
            // Preceded by a vowel
            if keystrokes[..len - 2].iter().any(|k| is_vowel_char(k.ch)) {
                return true;
            }
        }
    }

    // 3. Stop consonants (c, ch, p, t) can NEVER have Tilde (~), Grave (`), or Hook (?)
    // (e.g. 'text' typed with 'x' then 't' produces 'tẽt' which is phonetically impossible)
    if ends_with_stop_consonant(raw_chars)
        && (tone == Tone::Tilde || tone == Tone::Grave || tone == Tone::Hook)
    {
        return true;
    }

    // 4. Check V-C-V pattern in raw_chars
    // In Vietnamese, all vowels in a syllable must be contiguous.
    // Once a consonant appears after a vowel, there can NEVER be another vowel.
    let mut first_vowel_seen = false;
    let mut consonant_after_vowel_seen = false;

    for &(c, _) in raw_chars {
        let is_v = is_vowel_char(c);
        if !first_vowel_seen {
            if is_v {
                first_vowel_seen = true;
            }
        } else if !consonant_after_vowel_seen {
            if !is_v {
                consonant_after_vowel_seen = true;
            }
        } else if is_v {
            // Vowel after post-vowel consonant in raw_chars (e.g. 'code', 'time', 'name', 'data')
            return true;
        }
    }

    // 5. Check invalid final consonants in raw_chars
    if let Some(last_vowel_pos) = raw_chars.iter().rposition(|&(c, _)| is_vowel_char(c)) {
        let finals = &raw_chars[last_vowel_pos + 1..];

        if finals.len() == 1 {
            let fc = finals[0].0;
            let is_valid_single = match fc {
                'c' | 'm' | 'n' | 'p' | 't' => true,
                'k' => {
                    // Allow 'k' only for đắk / dak / đak
                    raw_chars.len() >= 3
                        && (raw_chars[0].0 == 'đ' || raw_chars[0].0 == 'd')
                        && (raw_chars[1].0 == 'a' || raw_chars[1].0 == 'ă')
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

        // Open-only diphthongs/triphthongs (ending in -i/-y/-u/-o except 'uy' and pre-transform 'uo')
        // cannot take any final consonant (e.g. 'b-a-s-i-c' -> 'basic', 'm-u-s-i-c' -> 'music').
        if !finals.is_empty()
            && vowel_count <= rhyme_vowels.len()
            && is_open_only_vowel_cluster(&rhyme_vowels[..vowel_count])
        {
            return true;
        }
    }

    false
}
