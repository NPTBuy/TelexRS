//! Browser Omnibox Focus Detection via SetWinEventHook + Lazy IUIAutomation.
//!
//! Tracks browser Omnibox/URL bar focus asynchronously without blocking the keyboard hook.
//! Uses zero-allocation UTF-16 stack buffer pre-filtering (`is_browser_window`) to ensure
//! UIAutomation COM calls only execute when a browser window is genuinely focused.

use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, SetWinEventHook, UnhookWinEvent,
    HWINEVENTHOOK,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetClassNameW, GetForegroundWindow, GA_ROOT, MSG,
};

/// Lock-free global flag indicating whether a browser Omnibox/address bar is currently focused
pub static IS_OMNIBOX_FOCUSED: AtomicBool = AtomicBool::new(false);

static OMNIBOX_THREAD_SPAWNED: AtomicBool = AtomicBool::new(false);

thread_local! {
    static THREAD_AUTOMATION: std::cell::RefCell<Option<IUIAutomation>> = const { std::cell::RefCell::new(None) };
}

/// Check if window belongs to a known browser (Chrome/Edge/Brave/Cốc Cốc/Firefox)
/// Uses stack-allocated buffer [u16; 64] - ZERO heap allocations!
pub(crate) unsafe fn is_browser_window(hwnd: HWND) -> bool {
    if hwnd.0.is_null() {
        return false;
    }
    let root = GetAncestor(hwnd, GA_ROOT);
    let target = if !root.0.is_null() { root } else { hwnd };

    let mut class_buf = [0u16; 64];
    let len = GetClassNameW(target, &mut class_buf);
    if len <= 0 {
        return false;
    }

    let class_name = &class_buf[..len as usize];

    // "Chrome_WidgetWin_1" in UTF-16: Chrome, Edge, Brave, CocCoc, Opera, Vivaldi, Arc
    const CHROME_CLASS: &[u16] = &[
        b'C' as u16, b'h' as u16, b'r' as u16, b'o' as u16, b'm' as u16, b'e' as u16,
        b'_' as u16, b'W' as u16, b'i' as u16, b'd' as u16, b'g' as u16, b'e' as u16,
        b't' as u16, b'W' as u16, b'i' as u16, b'n' as u16, b'_' as u16, b'1' as u16,
    ];

    // "MozillaWindowClass" in UTF-16: Firefox, Floorp, Waterfox, LibreWolf
    const MOZILLA_CLASS: &[u16] = &[
        b'M' as u16, b'o' as u16, b'z' as u16, b'i' as u16, b'l' as u16, b'l' as u16,
        b'a' as u16, b'W' as u16, b'i' as u16, b'n' as u16, b'd' as u16, b'o' as u16,
        b'w' as u16, b'C' as u16, b'l' as u16, b'a' as u16, b's' as u16, b's' as u16,
    ];

    class_name == CHROME_CLASS || class_name == MOZILLA_CLASS
}

/// Inspect currently focused element via UI Automation to check if it's an Omnibox
unsafe fn is_omnibox_element(element: &IUIAutomationElement) -> bool {
    if let Ok(class_name) = element.CurrentClassName() {
        let class_str = class_name.to_string();
        if class_str.contains("OmniboxViewViews")
            || class_str.contains("Omnibox")
            || class_str.contains("urlbar")
            || class_str.contains("AddressBar")
        {
            return true;
        }
    }
    if let Ok(auto_id) = element.CurrentAutomationId() {
        let id_str = auto_id.to_string();
        if id_str.contains("urlbar-input")
            || id_str.contains("address-bar")
            || id_str.contains("addressEdit")
        {
            return true;
        }
    }
    false
}

unsafe extern "system" fn focus_win_event_proc(
    _h_win_event_hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _id_event_thread: u32,
    _dwms_event_time: u32,
) {
    // Fast Win32 Class Pre-Filtering:
    // If the focused window's root is not a browser window, immediately clear flag without UIA!
    let target_hwnd = if !hwnd.0.is_null() {
        hwnd
    } else {
        GetForegroundWindow()
    };
    if !is_browser_window(target_hwnd) {
        IS_OMNIBOX_FOCUSED.store(false, Ordering::Relaxed);
        return;
    }

    // Only if confirmed to be a browser window: check Omnibox via UIA
    update_omnibox_focus_state();
}

fn update_omnibox_focus_state() {
    THREAD_AUTOMATION.with(|cell| {
        let mut borrow = cell.borrow_mut();
        if borrow.is_none() {
            // Lazy Init: Initialize COM & UIAutomation only on first browser encounter!
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                let auto: Option<IUIAutomation> =
                    CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok();
                *borrow = auto;
            }
        }

        if let Some(automation) = borrow.as_ref() {
            unsafe {
                if let Ok(element) = automation.GetFocusedElement() {
                    let is_omni = is_omnibox_element(&element);
                    IS_OMNIBOX_FOCUSED.store(is_omni, Ordering::Relaxed);
                } else {
                    IS_OMNIBOX_FOCUSED.store(false, Ordering::Relaxed);
                }
            }
        } else {
            IS_OMNIBOX_FOCUSED.store(false, Ordering::Relaxed);
        }
    });
}

/// Spawn a lightweight background thread using SetWinEventHook + Lazy IUIAutomation
/// to track browser Omnibox focus asynchronously without ever blocking the keyboard hook.
pub fn spawn_omnibox_detector() {
    if OMNIBOX_THREAD_SPAWNED.swap(true, Ordering::SeqCst) {
        return;
    }

    std::thread::Builder::new()
        .name("omnibox-detector".into())
        .spawn(|| unsafe {
            const EVENT_OBJECT_FOCUS: u32 = 0x8005;
            const WINEVENT_OUTOFCONTEXT: u32 = 0;

            let hook = SetWinEventHook(
                EVENT_OBJECT_FOCUS,
                EVENT_OBJECT_FOCUS,
                None,
                Some(focus_win_event_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            );

            let mut msg = MSG::default();
            while windows::Win32::UI::WindowsAndMessaging::GetMessageW(&mut msg, None, 0, 0).into() {
                let _ = windows::Win32::UI::WindowsAndMessaging::TranslateMessage(&msg);
                windows::Win32::UI::WindowsAndMessaging::DispatchMessageW(&msg);
            }

            if !hook.is_invalid() {
                let _ = UnhookWinEvent(hook);
            }

            THREAD_AUTOMATION.with(|cell| {
                if cell.borrow().is_some() {
                    *cell.borrow_mut() = None;
                    CoUninitialize();
                }
            });
        })
        .expect("Failed to spawn omnibox detector thread");
}

#[cfg(test)]
mod tests {
    #[test]
    fn test_browser_class_prefilter_constants() {
        // UTF-16 constant verification
        const CHROME_CLASS: &[u16] = &[
            b'C' as u16, b'h' as u16, b'r' as u16, b'o' as u16, b'm' as u16, b'e' as u16,
            b'_' as u16, b'W' as u16, b'i' as u16, b'd' as u16, b'g' as u16, b'e' as u16,
            b't' as u16, b'W' as u16, b'i' as u16, b'n' as u16, b'_' as u16, b'1' as u16,
        ];
        let chrome_str: Vec<u16> = "Chrome_WidgetWin_1".encode_utf16().collect();
        assert_eq!(CHROME_CLASS, chrome_str.as_slice());

        const MOZILLA_CLASS: &[u16] = &[
            b'M' as u16, b'o' as u16, b'z' as u16, b'i' as u16, b'l' as u16, b'l' as u16,
            b'a' as u16, b'W' as u16, b'i' as u16, b'n' as u16, b'd' as u16, b'o' as u16,
            b'w' as u16, b'C' as u16, b'l' as u16, b'a' as u16, b's' as u16, b's' as u16,
        ];
        let moz_str: Vec<u16> = "MozillaWindowClass".encode_utf16().collect();
        assert_eq!(MOZILLA_CLASS, moz_str.as_slice());
    }
}
