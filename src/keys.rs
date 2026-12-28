//! Ctrl+Alt+Enter, Left and Right while a session has the focus.
//!
//! The control grabs the whole keyboard with a low-level hook, so registered hot keys never fire,
//! and its own configurable ones proved unreliable. But every key passes the message queue of its
//! input thread, where a thread hook can take out ours before the session gets them.

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering::Relaxed};
use windows::{
    Win32::{
        Foundation::*,
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::Result,
};

/// Posted to the main window with a virtual key code in `wparam`.
pub const WM_KEY: u32 = WM_APP + 2;
pub const KEYS: [VIRTUAL_KEY; 3] = [VK_RETURN, VK_LEFT, VK_RIGHT];

static MAIN: AtomicIsize = AtomicIsize::new(0);

// What is held down, from the messages: the system's key state may miss keys the control grabs.
// Shared by all threads, because a switch moves the focus before the keys are released.
static CTRL: AtomicBool = AtomicBool::new(false);
static ALT: AtomicBool = AtomicBool::new(false);
/// The key taken out last, or 0. Its release must not reach a session either.
static TAKEN: AtomicUsize = AtomicUsize::new(0);

/// For when keys may be released without us seeing it.
pub fn forget() {
    CTRL.store(false, Relaxed);
    ALT.store(false, Relaxed);
    TAKEN.store(0, Relaxed);
}

/// Watches the thread of one input window for as long as this lives.
pub struct Watch {
    hook: HHOOK,
    pub input: HWND,
}

/// Tells where to post [`WM_KEY`].
pub fn init(main: HWND) {
    MAIN.store(main.0 as isize, Relaxed);
}

impl Watch {
    pub fn new(input: HWND) -> Result<Self> {
        unsafe {
            let thread = GetWindowThreadProcessId(input, None);
            Ok(Self { hook: SetWindowsHookExW(WH_GETMESSAGE, Some(on_message), None, thread)?, input })
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        unsafe {
            let _ = UnhookWindowsHookEx(self.hook);
        }
    }
}

extern "system" fn on_message(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if code == HC_ACTION as i32 && wp.0 as u32 == PM_REMOVE.0 {
            let msg = &mut *(lp.0 as *mut MSG);
            if take(msg) {
                msg.message = WM_NULL;
            }
        }
        CallNextHookEx(None, code, wp, lp)
    }
}

/// Looks at a message of any thread. True if it belongs to one of our combinations and must not
/// be handled any further.
pub fn take(msg: &MSG) -> bool {
    let down = matches!(msg.message, WM_KEYDOWN | WM_SYSKEYDOWN);
    (down || matches!(msg.message, WM_KEYUP | WM_SYSKEYUP))
        && on_key(msg.wParam.0, down, msg.lParam.0 & 1 << 30 != 0, || unsafe {
            let main = HWND(MAIN.load(Relaxed) as *mut _);
            let _ = PostMessageW(Some(main), WM_KEY, msg.wParam, LPARAM(0));
        })
}

fn on_key(vk: usize, down: bool, repeat: bool, fire: impl FnOnce()) -> bool {
    match VIRTUAL_KEY(vk as u16) {
        VK_CONTROL | VK_LCONTROL | VK_RCONTROL => CTRL.store(down, Relaxed),
        VK_MENU | VK_LMENU | VK_RMENU => ALT.store(down, Relaxed),
        _ if !down && TAKEN.load(Relaxed) == vk => {
            TAKEN.store(0, Relaxed);
            return true;
        }
        key if down && CTRL.load(Relaxed) && ALT.load(Relaxed) && KEYS.contains(&key) => {
            // holding the key down acts once
            if TAKEN.swap(vk, Relaxed) != vk || !repeat {
                fire();
            }
            return true;
        }
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_only_our_combinations_and_acts_once() {
        let press = |k: VIRTUAL_KEY, down, repeat| {
            let mut fired = false;
            let taken = on_key(k.0 as usize, down, repeat, || fired = true);
            (taken, fired)
        };
        let (pass, act, eat) = ((false, false), (true, true), (true, false));
        assert_eq!(press(VK_RETURN, true, false), pass);
        assert_eq!(press(VK_LCONTROL, true, false), pass);
        assert_eq!(press(VK_RETURN, true, false), pass);
        assert_eq!(press(VK_MENU, true, false), pass);
        assert_eq!(press(VK_RIGHT, true, false), act);
        assert_eq!(press(VK_RIGHT, true, true), eat);
        assert_eq!(press(VK_RIGHT, false, false), eat);
        assert_eq!(press(VK_RIGHT, true, false), act);
        assert_eq!(press(VK_DELETE, true, false), pass);
        assert_eq!(press(VK_MENU, false, false), pass);
        assert_eq!(press(VK_RIGHT, false, false), eat);
        assert_eq!(press(VK_LEFT, true, false), pass);
        press(VK_MENU, true, false);
        forget();
        assert_eq!(press(VK_LEFT, true, false), pass);
    }
}
