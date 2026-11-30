//! Telex Input Method implementation & tests.
//!
//! Handles Telex-specific modifier keystrokes:
//! - 'd' stroke: `dd` -> `đ`
//! - Circumflex: `aa` -> `â`, `ee` -> `ê`, `oo` -> `ô`
//! - Horn / Breve: `w` modifier on standalone `w`, `uo`, `ua`, `u`, `o`, `a`
//! - Tone keys: `s` (Sắc), `f` (Huyền), `r` (Hỏi), `x` (Ngã), `j` (Nặng), `z` (Xoá dấu)
//! - Double-key undo on repeat

use super::history::{KeystrokeOrigin, LastModifier, TaggedKeystroke};
use super::method::{InputMethod, InputMethodKind, SyllableBuffer};
use super::syllable::{ends_with_stop_consonant, find_vowel_pair};
use super::unicode_map::{is_vowel_char, Tone};
use super::ImeEngine;

pub use super::{EngineAction, WordSnapshot};

/// Telex input method configuration and dispatch
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TelexMethod;

impl InputMethod for TelexMethod {
    #[inline]
    fn kind(&self) -> InputMethodKind {
        InputMethodKind::Telex
    }

    #[inline]
    fn accepts_digit_keys(&self) -> bool {
        false
    }

    /// Double-key undo handler: pressing modifier twice reverts to literal
    fn try_undo_repeat(
        &mut self,
        lower: char,
        is_upper: bool,
        buf: &mut SyllableBuffer<'_>,
    ) -> bool {
        let is_undo = match (*buf.last_modifier, lower) {
            (LastModifier::StrokeD { .. }, 'd') => true,
            (LastModifier::Circumflex { orig_char, .. }, k) if k == orig_char => true,
            (LastModifier::HornWStandalone { .. }, 'w') => true,
            (LastModifier::HornWSingle { .. }, 'w') => true,
            (LastModifier::HornWPair { .. }, 'w') => true,
            (LastModifier::Tone(t), k) => matches!(
                (t, k),
                (Tone::Acute, 's')
                    | (Tone::Grave, 'f')
                    | (Tone::Hook, 'r')
                    | (Tone::Tilde, 'x')
                    | (Tone::Dot, 'j')
            ),
            (LastModifier::ToneRemoved { .. }, 'z') => true,
            _ => false,
        };

        if !is_undo {
            return false;
        }

        match *buf.last_modifier {
            LastModifier::StrokeD { idx } => {
                if idx < buf.raw_chars.len() {
                    let (_, up) = buf.raw_chars[idx];
                    buf.raw_chars[idx] = ('d', up);
                }
                buf.raw_chars.push(('d', is_upper));
            }
            LastModifier::Circumflex { idx, orig_char } => {
                if idx < buf.raw_chars.len() {
                    let (_, up) = buf.raw_chars[idx];
                    buf.raw_chars[idx] = (orig_char, up);
                }
                buf.raw_chars.push((orig_char, is_upper));
            }
            LastModifier::HornWStandalone { idx } => {
                // Standalone w at start of syllable -> ư; pressing w again (ww) reverts strictly to literal w
                if idx < buf.raw_chars.len() {
                    buf.raw_chars[idx] = ('w', is_upper);
                }
            }
            LastModifier::HornWSingle { idx, orig_char } => {
                // u + w -> ư, and uw + w reverts to uw
                if idx < buf.raw_chars.len() {
                    let (_, up) = buf.raw_chars[idx];
                    buf.raw_chars[idx] = (orig_char, up);
                }
                buf.raw_chars.push(('w', is_upper));
            }
            LastModifier::HornWPair {
                idx1,
                orig1,
                idx2,
                orig2,
            } => {
                if idx1 < buf.raw_chars.len() && idx2 < buf.raw_chars.len() {
                    let (_, up1) = buf.raw_chars[idx1];
                    let (_, up2) = buf.raw_chars[idx2];
                    buf.raw_chars[idx1] = (orig1, up1);
                    buf.raw_chars[idx2] = (orig2, up2);
                }
                buf.raw_chars.push(('w', is_upper));
            }
            LastModifier::Tone(_) => {
                *buf.tone = Tone::None;
                buf.raw_chars.push((lower, is_upper));
            }
            LastModifier::ToneRemoved { removed_tone } => {
                *buf.tone = removed_tone;
                buf.raw_chars.push(('z', is_upper));
            }
            LastModifier::None => unreachable!(),
        }

        *buf.last_modifier = LastModifier::None;
        buf.keystrokes.clear();
        for (i, &(c, up)) in buf.raw_chars.iter().enumerate() {
            buf.keystrokes.push(TaggedKeystroke {
                ch: c,
                is_upper: up,
                origin: KeystrokeOrigin::Char(i as u8),
            });
        }

        true
    }

    /// Try Telex modifiers (d stroke, circumflex, horn/breve, tone keys)
    fn try_modify(
        &mut self,
        lower: char,
        is_upper: bool,
        buf: &mut SyllableBuffer<'_>,
    ) -> bool {
        // 1. Check 'd' stroke: 'd' + 'd' -> 'đ'
        if lower == 'd' && try_stroke_d(is_upper, buf) {
            return true;
        }

        // 2. Check vowel circumflex: 'aa' -> 'â', 'ee' -> 'ê', 'oo' -> 'ô'
        if (lower == 'a' || lower == 'e' || lower == 'o') && try_circumflex(lower, is_upper, buf) {
            return true;
        }

        // 3. Check horn / breve ('w')
        if lower == 'w' && try_horn_breve(is_upper, buf) {
            return true;
        }

        // 4. Check tone keys: 's', 'f', 'r', 'x', 'j', 'z'
        let target_tone = match lower {
            's' => Some(Tone::Acute),
            'f' => Some(Tone::Grave),
            'r' => Some(Tone::Hook),
            'x' => Some(Tone::Tilde),
            'j' => Some(Tone::Dot),
            'z' => Some(Tone::None),
            _ => None,
        };

        if let Some(target) = target_tone {
            if try_apply_tone(target, buf) {
                return true;
            }
        }

        false
    }
}

/// Try transforming 'd' -> 'đ' / 'Đ'
fn try_stroke_d(is_upper: bool, buf: &mut SyllableBuffer<'_>) -> bool {
    if let Some((idx, &(last_c, last_up))) = buf.raw_chars.iter().enumerate().next_back() {
        if last_c == 'd' {
            buf.raw_chars[idx] = ('đ', is_upper || last_up);
            *buf.last_modifier = LastModifier::StrokeD { idx };
            buf.keystrokes.push(TaggedKeystroke {
                ch: 'd',
                is_upper,
                origin: KeystrokeOrigin::Modifier(idx as u8),
            });
            return true;
        }
    }
    false
}

/// Try circumflex: 'a'->'â', 'e'->'ê', 'o'->'ô'
fn try_circumflex(lower: char, is_upper: bool, buf: &mut SyllableBuffer<'_>) -> bool {
    let modified_char = match lower {
        'a' => 'â',
        'e' => 'ê',
        'o' => 'ô',
        _ => return false,
    };

    // Scan backwards for a matching plain vowel (supporting delayed typing)
    for i in (0..buf.raw_chars.len()).rev() {
        let (c, up) = buf.raw_chars[i];
        if c == lower {
            if i < buf.raw_chars.len() - 1 {
                let has_adjacent_vowel = (i > 0 && is_vowel_char(buf.raw_chars[i - 1].0))
                    || (i + 1 < buf.raw_chars.len() && is_vowel_char(buf.raw_chars[i + 1].0));
                if !has_adjacent_vowel {
                    return false;
                }
            }

            buf.raw_chars[i] = (modified_char, up || is_upper);
            *buf.last_modifier = LastModifier::Circumflex {
                idx: i,
                orig_char: lower,
            };
            buf.keystrokes.push(TaggedKeystroke {
                ch: lower,
                is_upper,
                origin: KeystrokeOrigin::Modifier(i as u8),
            });
            return true;
        }
    }

    false
}

/// Try horn/breve ('w') rules
fn try_horn_breve(is_upper: bool, buf: &mut SyllableBuffer<'_>) -> bool {
    // 1. Standalone 'w' at start of syllable
    if buf.raw_chars.is_empty() {
        buf.raw_chars.push(('ư', is_upper));
        *buf.last_modifier = LastModifier::HornWStandalone { idx: 0 };
        buf.keystrokes.push(TaggedKeystroke {
            ch: 'w',
            is_upper,
            origin: KeystrokeOrigin::Char(0),
        });
        return true;
    }

    // 2. Check compound 'uo' + 'w' -> 'ươ' (or 'uơ' for 'thuở', or 'qu' + 'ơ')
    if let Some((idx_u, idx_o)) = find_vowel_pair(buf.raw_chars, 'u', 'o') {
        let (_, up_u) = buf.raw_chars[idx_u];
        let (_, up_o) = buf.raw_chars[idx_o];

        let is_quo =
            idx_u == 1 && (buf.raw_chars[0].0 == 'q' || buf.raw_chars[0].0 == 'Q');

        if is_quo {
            buf.raw_chars[idx_o] = ('ơ', up_o);
            *buf.last_modifier = LastModifier::HornWSingle {
                idx: idx_o,
                orig_char: 'o',
            };
            buf.keystrokes.push(TaggedKeystroke {
                ch: 'w',
                is_upper,
                origin: KeystrokeOrigin::Modifier(idx_o as u8),
            });
            return true;
        }

        let is_thuo = idx_u == 2
            && buf.raw_chars.len() == 4
            && (buf.raw_chars[0].0 == 't' || buf.raw_chars[0].0 == 'T')
            && (buf.raw_chars[1].0 == 'h' || buf.raw_chars[1].0 == 'H');

        if is_thuo {
            buf.raw_chars[idx_u] = ('u', up_u);
            buf.raw_chars[idx_o] = ('ơ', up_o);
        } else {
            buf.raw_chars[idx_u] = ('ư', up_u);
            buf.raw_chars[idx_o] = ('ơ', up_o);
        }

        *buf.last_modifier = LastModifier::HornWPair {
            idx1: idx_u,
            orig1: 'u',
            idx2: idx_o,
            orig2: 'o',
        };
        buf.keystrokes.push(TaggedKeystroke {
            ch: 'w',
            is_upper,
            origin: KeystrokeOrigin::Modifier(idx_o as u8),
        });
        return true;
    }

    // 3. Check compound 'ua' + 'w' -> 'ưa' (or 'qu' + 'ă' for 'quăng')
    if let Some((idx_u, idx_a)) = find_vowel_pair(buf.raw_chars, 'u', 'a') {
        let (_, up_u) = buf.raw_chars[idx_u];
        let (_, up_a) = buf.raw_chars[idx_a];

        let is_qua =
            idx_u == 1 && (buf.raw_chars[0].0 == 'q' || buf.raw_chars[0].0 == 'Q');

        if is_qua {
            buf.raw_chars[idx_a] = ('ă', up_a);
            *buf.last_modifier = LastModifier::HornWSingle {
                idx: idx_a,
                orig_char: 'a',
            };
            buf.keystrokes.push(TaggedKeystroke {
                ch: 'w',
                is_upper,
                origin: KeystrokeOrigin::Modifier(idx_a as u8),
            });
            return true;
        }

        buf.raw_chars[idx_u] = ('ư', up_u);
        buf.raw_chars[idx_a] = ('a', up_a);
        *buf.last_modifier = LastModifier::HornWPair {
            idx1: idx_u,
            orig1: 'u',
            idx2: idx_a,
            orig2: 'a',
        };
        buf.keystrokes.push(TaggedKeystroke {
            ch: 'w',
            is_upper,
            origin: KeystrokeOrigin::Modifier(idx_a as u8),
        });
        return true;
    }

    // 4. Single vowel horn/breve ('u'->'ư', 'o'->'ơ', 'a'->'ă')
    for i in (0..buf.raw_chars.len()).rev() {
        let (c, up) = buf.raw_chars[i];
        let target = match c {
            'u' => Some('ư'),
            'o' => Some('ơ'),
            'a' => Some('ă'),
            _ => None,
        };
        if let Some(mod_c) = target {
            buf.raw_chars[i] = (mod_c, up || is_upper);
            *buf.last_modifier = LastModifier::HornWSingle {
                idx: i,
                orig_char: c,
            };
            buf.keystrokes.push(TaggedKeystroke {
                ch: 'w',
                is_upper,
                origin: KeystrokeOrigin::Modifier(i as u8),
            });
            return true;
        }
    }

    false
}

/// Try applying or switching tone marks (Free Tone Marking)
fn try_apply_tone(target_tone: Tone, buf: &mut SyllableBuffer<'_>) -> bool {
    let has_vowel = buf
        .raw_chars
        .iter()
        .any(|&(c, _)| is_vowel_char(c));
    if !has_vowel {
        return false;
    }

    // Special handling for Tone::None ('z'):
    // Only treat 'z' as a tone-removal command if the syllable currently has a non-empty tone.
    if target_tone == Tone::None {
        if *buf.tone == Tone::None {
            return false;
        }
        let removed_tone = *buf.tone;
        *buf.tone = Tone::None;
        *buf.last_modifier = LastModifier::ToneRemoved { removed_tone };
        buf.keystrokes.push(TaggedKeystroke {
            ch: 'z',
            is_upper: false,
            origin: KeystrokeOrigin::Tone,
        });
        return true;
    }

    // Stop consonants (c, ch, p, t) can ONLY take Acute or Dot tones in Vietnamese
    if (target_tone == Tone::Grave || target_tone == Tone::Hook || target_tone == Tone::Tilde)
        && ends_with_stop_consonant(buf.raw_chars)
    {
        return false;
    }

    let tone_ch = match target_tone {
        Tone::Acute => 's',
        Tone::Grave => 'f',
        Tone::Hook => 'r',
        Tone::Tilde => 'x',
        Tone::Dot => 'j',
        Tone::None => 'z',
    };

    *buf.tone = target_tone;
    *buf.last_modifier = LastModifier::Tone(target_tone);
    buf.keystrokes.push(TaggedKeystroke {
        ch: tone_ch,
        is_upper: false,
        origin: KeystrokeOrigin::Tone,
    });
    true
}

/// Canonical type alias for Telex IME Engine
pub type TelexEngine = ImeEngine<TelexMethod>;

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
                EngineAction::Transform {
                    delete_count,
                    replacement,
                } => {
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
                EngineAction::Transform {
                    delete_count,
                    replacement,
                } => {
                    for _ in 0..delete_count {
                        output.pop();
                    }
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
                EngineAction::Transform {
                    delete_count,
                    replacement,
                } => {
                    for _ in 0..delete_count {
                        output.pop();
                    }
                    output.push_str(&replacement);
                }
                EngineAction::Reset => output.push(ch),
            }
        }
        assert_eq!(output, "đến");
    }

    #[test]
    fn test_cross_space_delete_and_retype_preserves_previous_word() {
        let mut engine = TelexEngine::new();

        let type_seq = |eng: &mut TelexEngine, out: &mut String, s: &str| {
            for ch in s.chars() {
                if ch == ' ' {
                    eng.commit_current_word();
                    out.push(' ');
                    continue;
                }
                match eng.process_char(ch) {
                    EngineAction::PassThrough => out.push(ch),
                    EngineAction::Transform {
                        delete_count,
                        replacement,
                    } => {
                        for _ in 0..delete_count {
                            out.pop();
                        }
                        out.push_str(&replacement);
                    }
                    EngineAction::Reset => out.push(ch),
                }
            }
        };
        let bs = |eng: &mut TelexEngine, out: &mut String, n: usize| {
            for _ in 0..n {
                out.pop();
                eng.backspace();
            }
        };

        let mut screen = String::new();
        // 1. Type "một ngày chẳng nắng"
        type_seq(&mut engine, &mut screen, "mootj ngayf chawrng nawsng");
        assert_eq!(screen, "một ngày chẳng nắng");

        // 2. Delete "chẳng nắng" leaving trailing space after "ngày": "một ngày "
        bs(&mut engine, &mut screen, 4); // "nắng"
        bs(&mut engine, &mut screen, 1); // space before "nắng" -> pops "chẳng"
        bs(&mut engine, &mut screen, 5); // "chẳng"
        assert_eq!(screen, "một ngày ");

        // 3. Type an extra space then delete it -> must NOT pop "ngày" while space remains on screen
        type_seq(&mut engine, &mut screen, " ");
        assert_eq!(screen, "một ngày  ");
        bs(&mut engine, &mut screen, 1);
        assert_eq!(screen, "một ngày ");
        assert!(engine.raw_chars.is_empty());

        // 4. Retype "chẳng" -> "một ngày chẳng" (no "ngayfchawrng" merge/rollback!)
        type_seq(&mut engine, &mut screen, "chawrng");
        assert_eq!(screen, "một ngày chẳng");

        // 5. Delete space after "ngày" (after deleting "chẳng") and re-space before typing
        bs(&mut engine, &mut screen, 5); // "chẳng"
        bs(&mut engine, &mut screen, 1); // space after "ngày" -> pops "ngày"
        assert_eq!(screen, "một ngày");
        assert_eq!(engine.current_display, "ngày");
        type_seq(&mut engine, &mut screen, " chawrng");
        assert_eq!(screen, "một ngày chẳng");
    }

    #[test]
    fn test_free_tone_vowel_matrix_and_english_contrast() {
        // Free-tone Vietnamese (tone typed immediately after main vowel)
        assert_eq!(type_word("casi"), "cái");
        assert_eq!(type_word("cais"), "cái");
        assert_eq!(type_word("tasi"), "tái");
        assert_eq!(type_word("masi"), "mái");
        assert_eq!(type_word("lasi"), "lái");
        assert_eq!(type_word("mafi"), "mài");
        assert_eq!(type_word("gasi"), "gái");
        assert_eq!(type_word("quasi"), "quái");
        assert_eq!(type_word("quais"), "quái");
        assert_eq!(type_word("qusy"), "quý");
        assert_eq!(type_word("qufy"), "quỳ");
        assert_eq!(type_word("qusa"), "quá");
        assert_eq!(type_word("giari"), "giải");
        assert_eq!(type_word("gisa"), "giá");
        assert_eq!(type_word("baso"), "báo");
        assert_eq!(type_word("casu"), "cáu");
        assert_eq!(type_word("casy"), "cáy");
        assert_eq!(type_word("casau"), "cấu");
        assert_eq!(type_word("beso"), "béo");
        assert_eq!(type_word("nosi"), "nói");
        assert_eq!(type_word("tosi"), "tói");
        assert_eq!(type_word("toosi"), "tối");
        assert_eq!(type_word("tosoi"), "tối");
        assert_eq!(type_word("mowsi"), "mới");
        assert_eq!(type_word("tusi"), "túi");
        assert_eq!(type_word("musa"), "múa");
        assert_eq!(type_word("mufa"), "mùa");
        assert_eq!(type_word("misa"), "mía");
        assert_eq!(type_word("suwra"), "sửa");
        assert_eq!(type_word("cuowsi"), "cưới");
        assert_eq!(type_word("nguowfi"), "người");
        assert_eq!(type_word("tufy"), "tuỳ");
        assert_eq!(type_word("thusy"), "thuý");
        assert_eq!(type_word("hury"), "huỷ");
        assert_eq!(type_word("luxy"), "luỹ");
        assert_eq!(type_word("khore"), "khoẻ");
        assert_eq!(type_word("xofe"), "xoè");
        assert_eq!(type_word("nhofe"), "nhoè");

        // English contrast words MUST still roll back cleanly
        assert_eq!(type_word("case"), "case");
        assert_eq!(type_word("safe"), "safe");
        assert_eq!(type_word("base"), "base");
        assert_eq!(type_word("more"), "more");
        assert_eq!(type_word("core"), "core");
        assert_eq!(type_word("lose"), "lose");
        assert_eq!(type_word("rose"), "rose");
        assert_eq!(type_word("nose"), "nose");
        assert_eq!(type_word("hose"), "hose");
        assert_eq!(type_word("tore"), "tore");
        assert_eq!(type_word("chore"), "chore");
        assert_eq!(type_word("use"), "use");
        assert_eq!(type_word("cure"), "cure");
        assert_eq!(type_word("pure"), "pure");
        assert_eq!(type_word("rise"), "rise");
        assert_eq!(type_word("wise"), "wise");
        assert_eq!(type_word("fire"), "fire");
        assert_eq!(type_word("life"), "life");
        assert_eq!(type_word("wife"), "wife");
        assert_eq!(type_word("busy"), "busy");
        assert_eq!(type_word("bury"), "bury");
        assert_eq!(type_word("basic"), "basic");
        assert_eq!(type_word("basin"), "basin");
        assert_eq!(type_word("music"), "music");
        assert_eq!(type_word("posit"), "posit");
        assert_eq!(type_word("casio"), "casio");
        assert_eq!(type_word("casino"), "casino");
        assert_eq!(type_word("mains"), "mains");
        assert_eq!(type_word("pains"), "pains");
        assert_eq!(type_word("coins"), "coins");
    }

    #[test]
    fn test_cross_space_restoration() {
        let mut engine = TelexEngine::new();
        let mut output = String::new();

        // 1. Type "hoaf" -> "hoà"
        for ch in "hoaf".chars() {
            match engine.process_char(ch) {
                EngineAction::PassThrough => output.push(ch),
                EngineAction::Transform {
                    delete_count,
                    replacement,
                } => {
                    for _ in 0..delete_count {
                        output.pop();
                    }
                    output.push_str(&replacement);
                }
                EngineAction::Reset => output.push(ch),
            }
        }
        assert_eq!(output, "hoà");

        // 2. Space commits "hoà" to history
        match engine.process_char(' ') {
            EngineAction::PassThrough => output.push(' '),
            EngineAction::Transform {
                delete_count,
                replacement,
            } => {
                for _ in 0..delete_count {
                    output.pop();
                }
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
            EngineAction::Transform {
                delete_count,
                replacement,
            } => {
                for _ in 0..delete_count {
                    output.pop();
                }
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
            engine.process_char((b'a' + i) as char);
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
                code != 0x200B
                    && code != 0x200C
                    && code != 0x200D
                    && code != 0x2060
                    && code != 0xFEFF,
                "Result contains invisible zero-width character U+{:04X}: {}",
                code,
                result
            );
            assert!(
                !(0x0300..=0x036F).contains(&code),
                "Result contains decomposed combining mark U+{:04X}: {}",
                code,
                result
            );
        }
    }

    fn assert_clean_nfc_sentence(typed_sentence: &str, expected_sentence: &str) {
        let result = type_word(typed_sentence);
        assert_eq!(
            result, expected_sentence,
            "Failed typing sentence: {}",
            typed_sentence
        );
        for ch in result.chars() {
            let code = ch as u32;
            assert!(
                code != 0x200B
                    && code != 0x200C
                    && code != 0x200D
                    && code != 0x2060
                    && code != 0xFEFF,
                "Sentence contains invisible zero-width character U+{:04X}: {}",
                code,
                result
            );
            assert!(
                !(0x0300..=0x036F).contains(&code),
                "Sentence contains decomposed combining mark U+{:04X}: {}",
                code,
                result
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
        assert_clean_nfc_sentence("nuowcs chayr ddas monf", "nước chảy đá mòn");
        assert_clean_nfc_sentence("awn quar nhows ker troongf caay", "ăn quả nhớ kẻ trồng cây");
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
                EngineAction::Transform {
                    delete_count,
                    replacement,
                } => {
                    for _ in 0..delete_count {
                        output.pop();
                    }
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
            EngineAction::Transform {
                delete_count,
                replacement,
            } => {
                for _ in 0..delete_count {
                    output.pop();
                }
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
                EngineAction::Transform {
                    delete_count,
                    replacement,
                } => {
                    for _ in 0..delete_count {
                        output.pop();
                    }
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
            EngineAction::Transform {
                delete_count,
                replacement,
            } => {
                for _ in 0..delete_count {
                    output.pop();
                }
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
        assert_eq!(
            engine.compute_action("vie", false),
            EngineAction::PassThrough
        );

        // Transformation with multi-byte unicode
        engine.current_display = "viet".to_string();
        let action = engine.compute_action("việt", true);
        match action {
            EngineAction::Transform {
                delete_count,
                replacement,
            } => {
                assert_eq!(delete_count, 2);
                assert_eq!(replacement, "ệt");
            }
            _ => panic!("Expected Transform"),
        }

        // Exact match without transform -> PassThrough
        assert_eq!(
            engine.compute_action("viet", false),
            EngineAction::PassThrough
        );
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
                    EngineAction::Transform {
                        delete_count,
                        replacement,
                    } => {
                        for _ in 0..delete_count {
                            out.pop();
                        }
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
        engine.reset();
        output.clear();
        type_str(&mut engine, &mut output, "aa");
        assert_eq!(output, "â");
        press_bs(&mut engine, &mut output);
        assert_eq!(output, "");
        assert!(engine.raw_chars.is_empty());
        assert!(engine.keystrokes.is_empty());
        type_str(&mut engine, &mut output, "time");
        assert_eq!(output, "time");

        // 3. cas -> cá -> BS -> ode -> code (no caode ghost)
        engine.reset();
        output.clear();
        type_str(&mut engine, &mut output, "cas");
        assert_eq!(output, "cá");
        press_bs(&mut engine, &mut output);
        assert_eq!(output, "c");
        type_str(&mut engine, &mut output, "ode");
        assert_eq!(output, "code");

        // 4. toans -> toán -> BS -> d -> toad (no toand resurrection)
        engine.reset();
        output.clear();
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
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 32) as u32
        };

        let alphabet = [
            'a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j', 'k', 'l', 'm', 'n', 'o', 'p', 'q',
            'r', 's', 't', 'u', 'v', 'w', 'x', 'y', 'z',
        ];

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
                        EngineAction::Transform {
                            delete_count,
                            replacement,
                        } => {
                            for _ in 0..delete_count.min(output.len()) {
                                output.pop();
                            }
                            output.push_str(&replacement);
                        }
                        EngineAction::Reset => {
                            output.clear();
                        }
                    }
                }

                // Invariant: If raw_chars is empty, keystrokes MUST be empty (no ghost keys)
                if engine.raw_chars.is_empty() {
                    assert!(
                        engine.keystrokes.is_empty(),
                        "Ghost keystrokes detected when raw_chars is empty!"
                    );
                    assert_eq!(engine.tone, Tone::None);
                }
            }
        }
    }
}
