//! Win32 Low-Level Keyboard and Mouse Hooks with Anti-Desync Guards.
//!
//! Features:
//! - Loopback prevention: LLKHF_INJECTED & UNIK (0x554E494B) extra-info tag
//! - Lock-free foreground window switch detection (AtomicIsize)
//! - Ctrl + Shift hotkey state machine
//! - VNI digit routing readiness (decoupled via `engine.accepts_digit_keys()`)
//! - FFI safety: Zero unwrap/panics across Win32 boundaries

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::Mutex;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME,
    VK_INSERT, VK_LCONTROL, VK_LEFT, VK_LSHIFT, VK_NEXT, VK_OEM_1, VK_OEM_2, VK_OEM_3, VK_OEM_4,
    VK_OEM_5, VK_OEM_6, VK_OEM_7, VK_OEM_COMMA, VK_OEM_MINUS, VK_OEM_PERIOD, VK_OEM_PLUS,
    VK_PRIOR, VK_RCONTROL, VK_RETURN, VK_RIGHT, VK_RSHIFT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetForegroundWindow, SetWindowsHookExW, UnhookWindowsHookEx, HHOOK,
    KBDLLHOOKSTRUCT, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MBUTTONDOWN,
    WM_RBUTTONDOWN, WM_SYSKEYDOWN,
};

use super::injector::send_replacement_batch;
pub use super::injector::{
    build_normal_inputs_into, build_normal_replacement_inputs, build_omnibox_cancellation_inputs,
    UNIKEY_EXTRA_INFO,
};
use super::omnibox::spawn_omnibox_detector;
use crate::engine::{EngineAction, TelexEngine};

/// Global Vietnamese mode toggle flag (true = Vietnamese, false = English)
pub static VIETNAMESE_MODE: AtomicBool = AtomicBool::new(true);

/// Global hook handles stored as raw isize to implement Send/Sync
static KBD_HOOK: Mutex<Option<isize>> = Mutex::new(None);
static MOUSE_HOOK: Mutex<Option<isize>> = Mutex::new(None);

/// Global tracking of the foreground window to detect focus/window switches (lock-free)
static LAST_FOREGROUND_HWND: AtomicIsize = AtomicIsize::new(0);

/// Global Telex engine protected by Mutex
static ENGINE: Mutex<Option<TelexEngine>> = Mutex::new(None);

/// Track Shift + Ctrl key states for hotkey toggling
static CTRL_PRESSED: AtomicBool = AtomicBool::new(false);
static SHIFT_PRESSED: AtomicBool = AtomicBool::new(false);
static CTRL_SHIFT_DIRTY: AtomicBool = AtomicBool::new(false);

/// Optional HWND stored as raw isize to notify of mode toggles (updates tray icon, lock-free)
static NOTIFY_HWND: AtomicIsize = AtomicIsize::new(0);

pub const WM_APP_MODE_TOGGLED: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 2;

/// Check foreground window change; if focus switched, trigger hard_reset to avoid desync
#[inline]
fn check_foreground_window() {
    unsafe {
        let fg_hwnd = GetForegroundWindow();
        let fg_val = fg_hwnd.0 as isize;
        if fg_val != 0 {
            let last = LAST_FOREGROUND_HWND.swap(fg_val, Ordering::Relaxed);
            if last != 0 && last != fg_val {
                hard_reset_engine();
            }
        }
    }
}

/// Initialize and install low-level keyboard and mouse hooks
pub fn install_keyboard_hook(notify_hwnd: Option<HWND>) -> windows::core::Result<()> {
    // Spawn background Omnibox focus detector thread (SetWinEventHook + UI Automation)
    spawn_omnibox_detector();

    NOTIFY_HWND.store(
        notify_hwnd.map(|h| h.0 as isize).unwrap_or(0),
        Ordering::Relaxed,
    );

    if let Ok(mut engine_guard) = ENGINE.lock() {
        *engine_guard = Some(TelexEngine::new());
    }

    unsafe {
        let kbd_hook = SetWindowsHookExW(
            WH_KEYBOARD_LL,
            Some(low_level_keyboard_proc),
            None,
            0,
        )?;
        if let Ok(mut kbd_guard) = KBD_HOOK.lock() {
            *kbd_guard = Some(kbd_hook.0 as isize);
        }

        let mouse_hook = SetWindowsHookExW(
            WH_MOUSE_LL,
            Some(low_level_mouse_proc),
            None,
            0,
        )?;
        if let Ok(mut mouse_guard) = MOUSE_HOOK.lock() {
            *mouse_guard = Some(mouse_hook.0 as isize);
        }
    }

    Ok(())
}

/// Uninstall low-level keyboard and mouse hooks
pub fn uninstall_keyboard_hook() {
    if let Ok(mut kbd_guard) = KBD_HOOK.lock() {
        if let Some(hook_val) = kbd_guard.take() {
            unsafe {
                let hook = HHOOK(hook_val as *mut core::ffi::c_void);
                let _ = UnhookWindowsHookEx(hook);
            }
        }
    }

    if let Ok(mut mouse_guard) = MOUSE_HOOK.lock() {
        if let Some(hook_val) = mouse_guard.take() {
            unsafe {
                let hook = HHOOK(hook_val as *mut core::ffi::c_void);
                let _ = UnhookWindowsHookEx(hook);
            }
        }
    }
}

/// Hard reset: clear both active syllable buffer AND entire history stack
pub fn hard_reset_engine() {
    if let Ok(mut guard) = ENGINE.lock() {
        if let Some(engine) = guard.as_mut() {
            engine.hard_reset();
        }
    }
}

/// Reset active syllable buffer (without clearing word history)
pub fn reset_engine() {
    if let Ok(mut guard) = ENGINE.lock() {
        if let Some(engine) = guard.as_mut() {
            engine.reset();
        }
    }
}

/// Commit current word buffer into history stack
pub fn commit_word_engine() {
    if let Ok(mut guard) = ENGINE.lock() {
        if let Some(engine) = guard.as_mut() {
            engine.commit_current_word();
        }
    }
}

/// Low-level mouse hook: reset word buffer on mouse clicks (word boundary)
unsafe extern "system" fn low_level_mouse_proc(
    n_code: i32,
    w_param: WPARAM,
    l_param: LPARAM,
) -> LRESULT {
    if n_code >= 0 {
        let msg = w_param.0 as u32;
        if msg == WM_LBUTTONDOWN || msg == WM_RBUTTONDOWN || msg == WM_MBUTTONDOWN {
            check_foreground_window();
            hard_reset_engine();
        }
    }
    CallNextHookEx(None, n_code, w_param, l_param)
}

/// Check if virtual key is a word separator (Space, punctuation, or digits when not intercepted)
pub(crate) fn is_word_separator_key(vk: VIRTUAL_KEY, accepts_digits: bool) -> bool {
    let v = vk.0;
    if (0x30..=0x39).contains(&v) {
        return !accepts_digits;
    }
    matches!(
        vk,
        VK_SPACE
            | VK_OEM_PERIOD
            | VK_OEM_COMMA
            | VK_OEM_1
            | VK_OEM_2
            | VK_OEM_3
            | VK_OEM_4
            | VK_OEM_5
            | VK_OEM_6
            | VK_OEM_7
            | VK_OEM_PLUS
            | VK_OEM_MINUS
    )
}

/// Process Ctrl + Shift hotkey state machine.
/// Returns true if Vietnamese mode should be toggled (triggered on key-up of clean modifier sequence).
pub(crate) fn process_hotkey_event(vk: VIRTUAL_KEY, is_key_down: bool) -> bool {
    let is_ctrl = vk == VK_CONTROL || vk == VK_LCONTROL || vk == VK_RCONTROL;
    let is_shift = vk == VK_SHIFT || vk == VK_LSHIFT || vk == VK_RSHIFT;

    if is_ctrl || is_shift {
        if is_key_down {
            if is_ctrl {
                if !SHIFT_PRESSED.load(Ordering::Relaxed) {
                    CTRL_SHIFT_DIRTY.store(false, Ordering::Relaxed);
                }
                CTRL_PRESSED.store(true, Ordering::SeqCst);
            } else {
                if !CTRL_PRESSED.load(Ordering::Relaxed) {
                    CTRL_SHIFT_DIRTY.store(false, Ordering::Relaxed);
                }
                SHIFT_PRESSED.store(true, Ordering::SeqCst);
            }
            false
        } else {
            let triggered = CTRL_PRESSED.load(Ordering::SeqCst)
                && SHIFT_PRESSED.load(Ordering::SeqCst)
                && !CTRL_SHIFT_DIRTY.swap(true, Ordering::SeqCst);

            if is_ctrl {
                CTRL_PRESSED.store(false, Ordering::SeqCst);
            } else {
                SHIFT_PRESSED.store(false, Ordering::SeqCst);
            }
            if !CTRL_PRESSED.load(Ordering::SeqCst) && !SHIFT_PRESSED.load(Ordering::SeqCst) {
                CTRL_SHIFT_DIRTY.store(false, Ordering::SeqCst);
            }
            triggered
        }
    } else {
        if is_key_down
            && (CTRL_PRESSED.load(Ordering::Relaxed) || SHIFT_PRESSED.load(Ordering::Relaxed))
        {
            CTRL_SHIFT_DIRTY.store(true, Ordering::Relaxed);
        }
        false
    }
}

/// Low-level keyboard hook callback procedure
unsafe extern "system" fn low_level_keyboard_proc(
    n_code: i32,
    w_param: WPARAM,
    l_param: LPARAM,
) -> LRESULT {
    if n_code < 0 {
        return CallNextHookEx(None, n_code, w_param, l_param);
    }

    let kbd_struct = *(l_param.0 as *const KBDLLHOOKSTRUCT);

    // 1. Loopback prevention: Ignore all synthetic events injected by TelexRS (tagged with UNIKEY_EXTRA_INFO).
    if kbd_struct.dwExtraInfo == UNIKEY_EXTRA_INFO {
        return CallNextHookEx(None, n_code, w_param, l_param);
    }

    // 2. Anti-Desync: Detect foreground window switch (e.g. Alt+Tab, click another window)
    check_foreground_window();

    let msg = w_param.0 as u32;
    let is_key_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
    let vk = VIRTUAL_KEY(kbd_struct.vkCode as u16);

    // 3. Track Ctrl + Shift for Hotkey Toggle (trigger on key-up only if clean)
    if process_hotkey_event(vk, is_key_down) {
        toggle_vietnamese_mode();
        hard_reset_engine();
    }

    // Only process key-down events for typing transforms
    if !is_key_down {
        return CallNextHookEx(None, n_code, w_param, l_param);
    }

    // If Vietnamese mode is disabled, simply track word boundary resets
    if !VIETNAMESE_MODE.load(Ordering::Relaxed) {
        if vk == VK_BACK || vk == VK_SPACE || vk == VK_RETURN {
            hard_reset_engine();
        }
        return CallNextHookEx(None, n_code, w_param, l_param);
    }

    // 4. Anti-Desync Guard: Any Ctrl or Alt key combination
    let ctrl_down = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
    let alt_down = (GetKeyState(0x12) as u16 & 0x8000) != 0; // VK_MENU
    if ctrl_down || alt_down {
        hard_reset_engine();
        return CallNextHookEx(None, n_code, w_param, l_param);
    }

    // 5. Anti-Desync Guard: Cursor navigation keys
    if vk == VK_LEFT
        || vk == VK_RIGHT
        || vk == VK_UP
        || vk == VK_DOWN
        || vk == VK_HOME
        || vk == VK_END
        || vk == VK_PRIOR
        || vk == VK_NEXT
        || vk == VK_DELETE
        || vk == VK_INSERT
    {
        hard_reset_engine();
        return CallNextHookEx(None, n_code, w_param, l_param);
    }

    // 6. Anti-Desync Guard: Line/focus breaks (Enter, Tab, Escape)
    if vk == VK_RETURN || vk == VK_TAB || vk == VK_ESCAPE {
        hard_reset_engine();
        return CallNextHookEx(None, n_code, w_param, l_param);
    }

    // 7. Smart Backspace Popping
    if vk == VK_BACK {
        if let Ok(mut guard) = ENGINE.lock() {
            if let Some(engine) = guard.as_mut() {
                engine.backspace();
            }
        }
        return CallNextHookEx(None, n_code, w_param, l_param);
    }

    // Query whether the active engine accepts digits (false for Telex, true for VNI)
    let accepts_digits = if let Ok(guard) = ENGINE.lock() {
        guard.as_ref().map(|e| e.accepts_digit_keys()).unwrap_or(false)
    } else {
        false
    };

    // 8. Word separator keys (Space, standard punctuation, numbers when not intercepted): commit word to history
    if is_word_separator_key(vk, accepts_digits) {
        commit_word_engine();
        return CallNextHookEx(None, n_code, w_param, l_param);
    }

    // 9. Convert VK code to unicode character based on Shift/Caps state and digit routing
    let char_code = vk_to_char(vk, accepts_digits);
    if let Some(ch) = char_code {
        if let Ok(mut guard) = ENGINE.lock() {
            if let Some(engine) = guard.as_mut() {
                let action = engine.process_char(ch);
                match action {
                    EngineAction::PassThrough => {
                        return CallNextHookEx(None, n_code, w_param, l_param);
                    }
                    EngineAction::Transform {
                        delete_count,
                        replacement,
                    } => {
                        send_replacement_batch(delete_count, &replacement);
                        return LRESULT(1);
                    }
                    EngineAction::Reset => {
                        return CallNextHookEx(None, n_code, w_param, l_param);
                    }
                }
            }
        }
    } else {
        // Any other non-character key -> hard reset to avoid desync
        hard_reset_engine();
    }

    CallNextHookEx(None, n_code, w_param, l_param)
}

/// Convert virtual key to char considering Shift, CapsLock states, and digit routing
pub(crate) unsafe fn vk_to_char(vk: VIRTUAL_KEY, accepts_digits: bool) -> Option<char> {
    let vk_val = vk.0;

    // Alphabetic A-Z (0x41 - 0x5A)
    if (0x41..=0x5A).contains(&vk_val) {
        let is_shift = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
        let is_caps = (GetKeyState(0x14) as u16 & 0x0001) != 0; // VK_CAPITAL
        let is_upper = is_shift ^ is_caps;

        let base_char = (vk_val as u8) as char;
        return Some(if is_upper {
            base_char
        } else {
            base_char.to_ascii_lowercase()
        });
    }

    // Digits '0'-'9' (0x30 - 0x39) when input method accepts digit keys (e.g. VNI)
    if accepts_digits && (0x30..=0x39).contains(&vk_val) {
        return Some((vk_val as u8) as char);
    }

    None
}

/// Toggle Vietnamese mode and notify GUI / System Tray (lock-free)
pub fn toggle_vietnamese_mode() -> bool {
    let new_mode = !VIETNAMESE_MODE.load(Ordering::SeqCst);
    VIETNAMESE_MODE.store(new_mode, Ordering::SeqCst);

    let hwnd_val = NOTIFY_HWND.load(Ordering::Relaxed);
    if hwnd_val != 0 {
        unsafe {
            let hwnd = HWND(hwnd_val as *mut core::ffi::c_void);
            let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                hwnd,
                WM_APP_MODE_TOGGLED,
                WPARAM(if new_mode { 1 } else { 0 }),
                LPARAM(0),
            );
        }
    }

    new_mode
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ctrl_shift_hotkey_clean_toggle() {
        // Reset state
        CTRL_PRESSED.store(false, Ordering::SeqCst);
        SHIFT_PRESSED.store(false, Ordering::SeqCst);
        CTRL_SHIFT_DIRTY.store(false, Ordering::SeqCst);

        // 1. Clean Ctrl down -> Shift down -> Shift up (should toggle on key-up)
        assert!(!process_hotkey_event(VK_LCONTROL, true));
        assert!(!process_hotkey_event(VK_LSHIFT, true));
        assert!(process_hotkey_event(VK_LSHIFT, false)); // Triggered!
        assert!(!process_hotkey_event(VK_LCONTROL, false)); // Second key-up does NOT re-trigger

        // 2. Dirty combo: Ctrl down -> Shift down -> 'T' down -> Shift up -> Ctrl up (should NOT toggle)
        assert!(!process_hotkey_event(VK_LCONTROL, true));
        assert!(!process_hotkey_event(VK_LSHIFT, true));
        assert!(!process_hotkey_event(VIRTUAL_KEY(0x54), true)); // 'T' key down
        assert!(!process_hotkey_event(VK_LSHIFT, false)); // Should NOT trigger!
        assert!(!process_hotkey_event(VK_LCONTROL, false)); // Should NOT trigger!

        // 3. Reverse order: Shift down -> Ctrl down -> Ctrl up (should toggle on key-up)
        assert!(!process_hotkey_event(VK_LSHIFT, true));
        assert!(!process_hotkey_event(VK_LCONTROL, true));
        assert!(process_hotkey_event(VK_LCONTROL, false)); // Triggered!
        assert!(!process_hotkey_event(VK_LSHIFT, false)); // Second key-up does NOT re-trigger
    }

    #[test]
    fn test_vni_digit_routing_decoupling() {
        // When accepts_digits is false (Telex default):
        // Digits 0-9 are word separators
        for vk_code in 0x30..=0x39 {
            assert!(
                is_word_separator_key(VIRTUAL_KEY(vk_code), false),
                "Telex must treat digit 0x{:02X} as word separator",
                vk_code
            );
            assert_eq!(
                unsafe { vk_to_char(VIRTUAL_KEY(vk_code), false) },
                None,
                "Telex must not convert digit 0x{:02X} via vk_to_char",
                vk_code
            );
        }

        // When accepts_digits is true (VNI readiness):
        // Digits 0-9 are NOT word separators, but are converted to '0'..'9' characters
        for vk_code in 0x30..=0x39 {
            assert!(
                !is_word_separator_key(VIRTUAL_KEY(vk_code), true),
                "VNI must NOT treat digit 0x{:02X} as word separator",
                vk_code
            );
            assert_eq!(
                unsafe { vk_to_char(VIRTUAL_KEY(vk_code), true) },
                Some((vk_code as u8) as char),
                "VNI must convert digit 0x{:02X} to character",
                vk_code
            );
        }
    }
}
