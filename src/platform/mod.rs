//! Windows Platform Integration.
//!
//! Provides modular Win32 submodules:
//! - `hook`: Low-level keyboard & mouse hooks, anti-desync guards, hotkey tracking
//! - `injector`: Atomic SendInput batch generation, reusable thread-local buffers
//! - `omnibox`: Background focus tracking for browser Omniboxes
//! - `tray`: System tray icon, notifications, and context menu

pub mod hook;
pub mod injector;
pub mod omnibox;
pub mod tray;

pub use hook::{
    commit_word_engine, hard_reset_engine, install_keyboard_hook, reset_engine,
    toggle_vietnamese_mode, uninstall_keyboard_hook, VIETNAMESE_MODE, WM_APP_MODE_TOGGLED,
};
pub use injector::{
    build_normal_inputs_into, build_normal_replacement_inputs, build_omnibox_cancellation_inputs,
    UNIKEY_EXTRA_INFO,
};
pub use omnibox::{spawn_omnibox_detector, IS_OMNIBOX_FOCUSED};
pub use tray::{TrayIcon, WM_APP_TRAY_MSG};
