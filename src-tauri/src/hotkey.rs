//! Native single-key hotkey monitoring (hold-to-record mode).
//!
//! Detects Right Command (macOS) or Right Control (Windows):
//!   1. Key pressed -> start recording callback
//!   2. Key released -> stop recording callback
//!
//! macOS: Uses NSEvent global/local monitors (runs on NSApplication main RunLoop,
//!        immune to App Nap — the OS keeps the app responsive while monitoring).
//! Windows: Uses SetWindowsHookExW low-level keyboard hook.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

/// Debounce interval (ms) to prevent double-fires.
const DEBOUNCE_MS: u64 = 300;

static CALLBACK_START: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>> = std::sync::OnceLock::new();
static CALLBACK_STOP: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>> = std::sync::OnceLock::new();
static DEBOUNCE_LAST: AtomicU64 = AtomicU64::new(0);
static PAUSED: AtomicBool = AtomicBool::new(false);
static MONOTONIC_START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

fn trigger_start() {
    if PAUSED.load(Ordering::SeqCst) {
        return;
    }
    let now = now_ms();
    let last = DEBOUNCE_LAST.load(Ordering::SeqCst);
    if last != 0 && now.saturating_sub(last) < DEBOUNCE_MS {
        return;
    }
    DEBOUNCE_LAST.store(now, Ordering::SeqCst);

    if let Some(cb) = CALLBACK_START.get() {
        cb();
    }
}

fn trigger_stop() {
    if PAUSED.load(Ordering::SeqCst) {
        return;
    }
    if let Some(cb) = CALLBACK_STOP.get() {
        cb();
    }
}

fn now_ms() -> u64 {
    MONOTONIC_START
        .get_or_init(Instant::now)
        .elapsed()
        .as_millis() as u64
}

/// Temporarily disable the native hotkey (e.g. while capturing a custom shortcut).
pub fn pause() {
    PAUSED.store(true, Ordering::SeqCst);
}

/// Re-enable the native hotkey.
pub fn resume() {
    PAUSED.store(false, Ordering::SeqCst);
}

/// Start the native hotkey monitor (hold-to-record mode).
/// on_start is called when the key is pressed, on_stop when released.
pub fn start(
    on_start: impl Fn() + Send + Sync + 'static,
    on_stop: impl Fn() + Send + Sync + 'static,
) {
    let _ = CALLBACK_START.set(Box::new(on_start));
    let _ = CALLBACK_STOP.set(Box::new(on_stop));
    platform::start();
}

// ── macOS: NSEvent global + local monitors ───────────────────────────────────

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use block2::RcBlock;
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};
    use std::ptr::NonNull;

    // NSEventMask values
    const NS_FLAGS_CHANGED_MASK: u64 = 1 << 12;
    const NS_KEY_DOWN_MASK: u64 = 1 << 10;

    // Virtual key code for Right Command
    const K_VK_RIGHT_COMMAND: u16 = 0x36;

    // NSEventModifierFlags — Command key bit
    const NS_COMMAND_KEY_MASK: u64 = 1 << 20;

    static KEY_DOWN: AtomicBool = AtomicBool::new(false);

    fn handle_event(event: &AnyObject) {
        let keycode: u16 = unsafe { msg_send![event, keyCode] };
        let flags: u64 = unsafe { msg_send![event, modifierFlags] };

        if keycode == K_VK_RIGHT_COMMAND {
            let cmd_down = (flags & NS_COMMAND_KEY_MASK) != 0;
            if cmd_down {
                // Right Command pressed
                if !KEY_DOWN.swap(true, Ordering::SeqCst) {
                    trigger_start();
                }
            } else if KEY_DOWN.swap(false, Ordering::SeqCst) {
                // Right Command released
                trigger_stop();
            }
        }
    }

    pub fn start() {
        let mask: u64 = NS_FLAGS_CHANGED_MASK | NS_KEY_DOWN_MASK;

        let global_block = RcBlock::new(|event: NonNull<AnyObject>| {
            handle_event(unsafe { event.as_ref() });
        });

        let local_block = RcBlock::new(|event: NonNull<AnyObject>| -> *mut AnyObject {
            handle_event(unsafe { event.as_ref() });
            event.as_ptr()
        });

        unsafe {
            let cls = AnyClass::get(c"NSEvent").expect("NSEvent class not found");

            let _: *mut AnyObject = msg_send![
                cls,
                addGlobalMonitorForEventsMatchingMask: mask,
                handler: &*global_block
            ];

            let _: *mut AnyObject = msg_send![
                cls,
                addLocalMonitorForEventsMatchingMask: mask,
                handler: &*local_block
            ];
        }

        std::mem::forget(global_block);
        std::mem::forget(local_block);

        log::info!("Native hotkey started (Right Command, hold-to-record mode)");
    }
}

// ── Windows: Low-level keyboard hook ─────────────────────────────────────────

#[cfg(target_os = "windows")]
mod platform {
    use super::*;
    use std::ffi::c_void;
    use std::sync::atomic::AtomicPtr;
    use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetMessageW, SetWindowsHookExW, KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL,
        WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
    };

    const VK_RCONTROL: u32 = 0xA3;

    static KEY_DOWN: AtomicBool = AtomicBool::new(false);
    static HOOK: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

    unsafe extern "system" fn hook_proc(code: i32, w_param: WPARAM, l_param: LPARAM) -> LRESULT {
        if code >= 0 {
            let kbd = *(l_param as *const KBDLLHOOKSTRUCT);
            let vk = kbd.vkCode;
            let is_down = w_param == WM_KEYDOWN as usize || w_param == WM_SYSKEYDOWN as usize;
            let is_up = w_param == WM_KEYUP as usize || w_param == WM_SYSKEYUP as usize;

            if vk == VK_RCONTROL {
                if is_down && !KEY_DOWN.swap(true, Ordering::SeqCst) {
                    trigger_start();
                } else if is_up && KEY_DOWN.swap(false, Ordering::SeqCst) {
                    trigger_stop();
                }
            }
        }

        let h = HOOK.load(Ordering::SeqCst);
        unsafe { CallNextHookEx(h, code, w_param, l_param) }
    }

    pub fn start() {
        std::thread::spawn(|| unsafe {
            let hmod = GetModuleHandleW(std::ptr::null());
            let hook = SetWindowsHookExW(
                WH_KEYBOARD_LL,
                Some(hook_proc),
                hmod,
                0,
            );
            if hook.is_null() {
                log::error!("Failed to install keyboard hook");
                return;
            }
            HOOK.store(hook, Ordering::SeqCst);
            log::info!("Native hotkey started (Right Control, hold-to-record mode)");

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {}
        });
    }
}

// ── Linux: no-op (use global_shortcut fallback) ──────────────────────────────

#[cfg(target_os = "linux")]
mod platform {
    pub fn start() {
        log::info!("Native hotkey not available on Linux; use global shortcut");
    }
}
