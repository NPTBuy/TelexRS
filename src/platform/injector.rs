//! Atomic Win32 Input Injection & Reusable Buffers.
//!
//! Provides zero-allocation SendInput batch creation, loopback prevention tags,
//! and the Omnibox autocomplete-cancellation sequence.

use std::sync::atomic::Ordering;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, VIRTUAL_KEY, VK_BACK, VK_SPACE,
};

use super::omnibox::IS_OMNIBOX_FOCUSED;

/// Magic tag to mark synthetic keystrokes injected by TelexRS
pub const UNIKEY_EXTRA_INFO: usize = 0x554E494B; // "UNIK"

thread_local! {
    static REUSABLE_INPUTS: std::cell::RefCell<Vec<INPUT>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Fill a reusable `Vec<INPUT>` with the atomic batch of SendInput events for normal text inputs.
/// Reuses existing vector capacity to achieve ZERO heap allocations in the hook hot path.
pub fn build_normal_inputs_into(inputs: &mut Vec<INPUT>, delete_count: usize, replacement: &str) {
    let char_count = replacement.chars().count();
    let needed = delete_count * 2 + char_count * 4;
    if inputs.capacity() < needed {
        inputs.reserve(needed - inputs.capacity());
    }

    // 1. VK_BACK events to delete old characters
    for _ in 0..delete_count {
        inputs.push(create_key_input(VK_BACK, false));
        inputs.push(create_key_input(VK_BACK, true));
    }

    // 2. Replacement UTF-16 KEYEVENTF_UNICODE characters
    if !replacement.is_empty() {
        let mut utf16_buf = [0u16; 2];
        for ch in replacement.chars() {
            for &unit in ch.encode_utf16(&mut utf16_buf).iter() {
                inputs.push(create_unicode_codeunit_input(unit, false));
                inputs.push(create_unicode_codeunit_input(unit, true));
            }
        }
    }
}

/// Build the atomic batch of SendInput events for normal text inputs.
/// Contains delete_count of VK_BACK (down+up) followed by replacement UTF-16 KEYEVENTF_UNICODE (down+up).
/// Guaranteed ZERO VK_SPACE, ZERO thread::sleep, ZERO invisible characters.
pub fn build_normal_replacement_inputs(delete_count: usize, replacement: &str) -> Vec<INPUT> {
    let char_count = replacement.chars().count();
    let total_capacity = delete_count * 2 + char_count * 4;
    let mut batch_inputs: Vec<INPUT> = Vec::with_capacity(total_capacity);
    build_normal_inputs_into(&mut batch_inputs, delete_count, replacement);
    batch_inputs
}

/// Build the Omnibox autocomplete-cancellation inputs (VK_SPACE down/up + VK_BACK down/up)
pub fn build_omnibox_cancellation_inputs() -> [INPUT; 4] {
    [
        create_key_input(VK_SPACE, false),
        create_key_input(VK_SPACE, true),
        create_key_input(VK_BACK, false),
        create_key_input(VK_BACK, true),
    ]
}

/// Inject Backspaces and replacement Unicode characters.
/// - If IS_OMNIBOX_FOCUSED is true: applies the VK_SPACE + VK_BACK autocomplete-cancellation workaround
///   for browser address bars (Chrome/Edge/Brave/Firefox/etc.) where inline autocomplete highlights text.
/// - For ALL normal text inputs (web inputs/textareas, Monkeytype, editors, IDEs, chat boxes):
///   dispatches VK_BACK events and UTF-16 KEYEVENTF_UNICODE events together in a single atomic SendInput batch
///   with zero VK_SPACE, zero thread::sleep, and zero invisible characters.
/// - Achieves ZERO heap allocations in the hot path by reusing thread-local buffers.
pub(crate) fn send_replacement_batch(delete_count: usize, replacement: &str) {
    let is_omnibox = IS_OMNIBOX_FOCUSED.load(Ordering::Relaxed);

    if is_omnibox && delete_count > 0 {
        // 1. Omnibox autocomplete-cancellation trick:
        // Synthetic VK_SPACE (down + up) followed by synthetic VK_BACK (down + up)
        // collapses inline autocomplete selections in browser Omniboxes.
        let cancel_inputs = build_omnibox_cancellation_inputs();
        unsafe {
            SendInput(&cancel_inputs, std::mem::size_of::<INPUT>() as i32);
        }

        // Brief yield so target address bar cancels its inline autocomplete selection
        std::thread::sleep(std::time::Duration::from_millis(2));

        REUSABLE_INPUTS.with(|cell| {
            let mut inputs = cell.borrow_mut();

            // 2. Dispatch VK_BACK events
            inputs.clear();
            for _ in 0..delete_count {
                inputs.push(create_key_input(VK_BACK, false));
                inputs.push(create_key_input(VK_BACK, true));
            }
            if !inputs.is_empty() {
                unsafe {
                    SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
                }
            }

            // Brief yield before replacement characters
            std::thread::sleep(std::time::Duration::from_millis(1));

            // 3. Inject replacement UTF-16 KEYEVENTF_UNICODE characters
            if !replacement.is_empty() {
                inputs.clear();
                let mut utf16_buf = [0u16; 2];
                for ch in replacement.chars() {
                    for &unit in ch.encode_utf16(&mut utf16_buf).iter() {
                        inputs.push(create_unicode_codeunit_input(unit, false));
                        inputs.push(create_unicode_codeunit_input(unit, true));
                    }
                }
                unsafe {
                    SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
                }
            }
        });
    } else {
        // Normal text fields (web inputs, typing tests, editors, IDEs, chat boxes):
        // Single atomic batch of VK_BACKs followed immediately by UTF-16 KEYEVENTF_UNICODE
        // Zero VK_SPACE, zero thread::sleep, zero race conditions, zero heap allocation!
        REUSABLE_INPUTS.with(|cell| {
            let mut inputs = cell.borrow_mut();
            inputs.clear();
            build_normal_inputs_into(&mut inputs, delete_count, replacement);
            if !inputs.is_empty() {
                unsafe {
                    SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
                }
            }
        });
    }
}

pub(crate) fn create_key_input(vk: VIRTUAL_KEY, key_up: bool) -> INPUT {
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if key_up {
        flags |= KEYEVENTF_KEYUP;
    }

    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: UNIKEY_EXTRA_INFO,
            },
        },
    }
}

pub(crate) fn create_unicode_codeunit_input(unit: u16, key_up: bool) -> INPUT {
    let mut flags = KEYEVENTF_UNICODE;
    if key_up {
        flags |= KEYEVENTF_KEYUP;
    }

    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0),
                wScan: unit,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: UNIKEY_EXTRA_INFO,
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{EngineAction, TelexEngine};

    #[test]
    fn test_normal_inputs_zero_space_and_atomic() {
        let inputs = build_normal_replacement_inputs(2, "việt");

        // 2 backspaces * 2 (down+up) + 4 chars * 2 (down+up) = 12 inputs
        assert_eq!(inputs.len(), 12);

        // Verify zero VK_SPACE
        for inp in &inputs {
            let ki = unsafe { inp.Anonymous.ki };
            assert_ne!(
                ki.wVk, VK_SPACE,
                "Normal text replacement batch must NEVER contain VK_SPACE!"
            );
            assert_eq!(
                ki.dwExtraInfo, UNIKEY_EXTRA_INFO,
                "All synthetic inputs must be tagged with UNIKEY_EXTRA_INFO"
            );
        }

        // Verify backspaces
        for (i, inp) in inputs.iter().take(4).enumerate() {
            let ki = unsafe { inp.Anonymous.ki };
            assert_eq!(ki.wVk, VK_BACK);
            if i % 2 == 0 {
                assert_eq!(ki.dwFlags, KEYBD_EVENT_FLAGS(0));
            } else {
                assert_eq!(ki.dwFlags, KEYEVENTF_KEYUP);
            }
        }

        // Verify unicode code units are clean NFC and have no zero-width spaces or combining marks
        for inp in inputs.iter().skip(4) {
            let ki = unsafe { inp.Anonymous.ki };
            assert_eq!(ki.wVk, VIRTUAL_KEY(0));
            let unit = ki.wScan;
            assert_ne!(unit, 0x200B, "Must not contain U+200B zero-width space");
            assert_ne!(unit, 0x2060, "Must not contain U+2060 word joiner");
            assert_ne!(
                unit, 0xFEFF,
                "Must not contain U+FEFF zero-width no-break space"
            );
            assert!(
                !(0x0300..=0x036F).contains(&unit),
                "Must not contain decomposed combining mark U+{:04X}",
                unit
            );
        }
    }

    #[test]
    fn test_omnibox_cancellation_inputs() {
        let cancel = build_omnibox_cancellation_inputs();
        assert_eq!(cancel.len(), 4);

        // 1. VK_SPACE down
        let ki0 = unsafe { cancel[0].Anonymous.ki };
        assert_eq!(ki0.wVk, VK_SPACE);
        assert_eq!(ki0.dwFlags, KEYBD_EVENT_FLAGS(0));
        assert_eq!(ki0.dwExtraInfo, UNIKEY_EXTRA_INFO);

        // 2. VK_SPACE up
        let ki1 = unsafe { cancel[1].Anonymous.ki };
        assert_eq!(ki1.wVk, VK_SPACE);
        assert_eq!(ki1.dwFlags, KEYEVENTF_KEYUP);

        // 3. VK_BACK down
        let ki2 = unsafe { cancel[2].Anonymous.ki };
        assert_eq!(ki2.wVk, VK_BACK);
        assert_eq!(ki2.dwFlags, KEYBD_EVENT_FLAGS(0));

        // 4. VK_BACK up
        let ki3 = unsafe { cancel[3].Anonymous.ki };
        assert_eq!(ki3.wVk, VK_BACK);
        assert_eq!(ki3.dwFlags, KEYEVENTF_KEYUP);
    }

    #[test]
    fn test_corpus_replacement_batching_zero_space() {
        let test_words = [
            ("tieengs", "tiếng"),
            ("vieetj", "việt"),
            ("truongwf", "trường"),
            ("nguoiwf", "người"),
            ("suawr", "sửa"),
            ("giuawx", "giữa"),
            ("hoaf", "hoà"),
            ("thuyr", "thuỷ"),
        ];

        for (typed, expected) in test_words {
            let mut engine = TelexEngine::new();
            let mut rendered = String::new();

            for ch in typed.chars() {
                let action = engine.process_char(ch);
                match action {
                    EngineAction::PassThrough => rendered.push(ch),
                    EngineAction::Transform {
                        delete_count,
                        replacement,
                    } => {
                        let inputs = build_normal_replacement_inputs(delete_count, &replacement);

                        for inp in &inputs {
                            let ki = unsafe { inp.Anonymous.ki };
                            assert_ne!(
                                ki.wVk, VK_SPACE,
                                "Premature VK_SPACE found while typing '{}' -> '{}'!",
                                typed, expected
                            );
                            assert_eq!(ki.dwExtraInfo, UNIKEY_EXTRA_INFO);
                        }

                        for _ in 0..delete_count {
                            rendered.pop();
                        }
                        rendered.push_str(&replacement);
                    }
                    EngineAction::Reset => rendered.push(ch),
                }
            }
            assert_eq!(rendered, expected);
        }
    }

    #[test]
    fn test_reusable_input_buffer_zero_alloc() {
        let mut reusable: Vec<INPUT> = Vec::with_capacity(32);

        // First pass
        build_normal_inputs_into(&mut reusable, 1, "ơ");
        assert_eq!(reusable.len(), 4); // 2 backspaces + 2 unicode code units
        let initial_cap = reusable.capacity();
        assert!(initial_cap >= 32);

        // Second pass: clear and reuse
        reusable.clear();
        build_normal_inputs_into(&mut reusable, 2, "việt");
        assert_eq!(reusable.len(), 12); // 4 backspaces + 8 unicode code units
        assert_eq!(reusable.capacity(), initial_cap);
    }
}
