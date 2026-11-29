//! Vietnamese Syllable Model & Orthographic Tone Placement.
//!
//! Provides zero-allocation syllable rendering, stop-consonant detection,
//! and standard Vietnamese tone placement rules (e.g. 'qu' and 'gi' handling,
//! diphthongs and triphthongs, circumflex/horn priority).

use super::unicode_map::{
    apply_tone_to_char, is_vowel_char, strip_tone_from_char, to_vietnamese_uppercase, Tone,
};

/// Select the vowel index that receives the tone mark based on Standard Vietnamese Orthography
pub fn select_tone_vowel_index(chars: &[(char, bool)], vowel_indices: &[usize]) -> usize {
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

/// Apply tone to an in-place slice of `(char, bool)`
fn apply_tone_to_slice(chars: &mut [(char, bool)], tone: Tone) {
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
    for (i, item) in chars.iter().enumerate().skip(vowel_start_idx) {
        if is_vowel_char(item.0) && vowel_count < vowel_indices.len() {
            vowel_indices[vowel_count] = i;
            vowel_count += 1;
        }
    }
    let active_vowels = &vowel_indices[..vowel_count];

    if vowel_count == 0 {
        return;
    }

    // 3. Determine target vowel index according to Standard Tone Placement Rules
    let target_idx = select_tone_vowel_index(chars, active_vowels);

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
}

/// Render full Vietnamese syllable into a provided destination buffer.
/// Uses fixed-size stack buffer for `<= 32` characters (zero heap allocation).
pub fn build_syllable_with_tone_into(
    raw_chars: &[(char, bool)],
    tone: Tone,
    out: &mut String,
) {
    out.clear();
    if raw_chars.is_empty() {
        return;
    }

    if tone == Tone::None {
        for &(c, up) in raw_chars {
            let stripped = strip_tone_from_char(c);
            out.push(if up {
                to_vietnamese_uppercase(stripped)
            } else {
                stripped
            });
        }
        return;
    }

    let len = raw_chars.len();
    if len <= 32 {
        let mut buf = [('\0', false); 32];
        buf[..len].copy_from_slice(raw_chars);
        apply_tone_to_slice(&mut buf[..len], tone);
        for &(c, up) in &buf[..len] {
            out.push(if up {
                to_vietnamese_uppercase(c)
            } else {
                c
            });
        }
    } else {
        let mut heap_chars = raw_chars.to_vec();
        apply_tone_to_slice(&mut heap_chars, tone);
        for &(c, up) in &heap_chars {
            out.push(if up {
                to_vietnamese_uppercase(c)
            } else {
                c
            });
        }
    }
}

/// Build the full Vietnamese syllable with proper Tone Placement
pub fn build_syllable_with_tone(raw_chars: &[(char, bool)], tone: Tone) -> String {
    let mut out = String::with_capacity(raw_chars.len() * 2);
    build_syllable_with_tone_into(raw_chars, tone, &mut out);
    out
}

/// Check if word buffer ends in Vietnamese stop consonants: c, ch, p, t
pub fn ends_with_stop_consonant(raw_chars: &[(char, bool)]) -> bool {
    let len = raw_chars.len();
    if len == 0 {
        return false;
    }

    // Check final 'ch'
    if len >= 2 && raw_chars[len - 2].0 == 'c' && raw_chars[len - 1].0 == 'h' {
        return raw_chars[..len - 2].iter().any(|&(c, _)| is_vowel_char(c));
    }

    // Check final 'c', 'p', 't'
    let last_c = raw_chars[len - 1].0;
    if last_c == 'c' || last_c == 'p' || last_c == 't' {
        return raw_chars[..len - 1].iter().any(|&(c, _)| is_vowel_char(c));
    }

    false
}

/// Find index pair of two adjacent vowels in raw_chars
pub fn find_vowel_pair(raw_chars: &[(char, bool)], v1: char, v2: char) -> Option<(usize, usize)> {
    for i in 0..raw_chars.len().saturating_sub(1) {
        if raw_chars[i].0 == v1 && raw_chars[i + 1].0 == v2 {
            return Some((i, i + 1));
        }
    }
    None
}
