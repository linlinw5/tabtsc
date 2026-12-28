#![cfg_attr(not(test), windows_subsystem = "windows")]

mod about;
mod app;
mod choose;
mod config;
mod dialog;
mod editor;
mod field;
mod home;
mod keys;
mod log;
mod logos;
mod ole;
mod rdp;
mod resize;
mod scroll;
mod secret;
mod state;
mod tabbar;

use std::time::{Duration, Instant};
use windows::{
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError, WAIT_ABANDONED, WAIT_OBJECT_0},
        System::{
            Ole::{OleInitialize, OleUninitialize},
            Threading::{CreateMutexW, WaitForSingleObject},
        },
        UI::WindowsAndMessaging::*,
    },
    core::{Result, w},
};

/// Longer than `QUIT_LIMIT` in app.rs, after which a stuck instance ends itself.
const INSTANCE_WAIT: Duration = Duration::from_secs(15);

/// Two instances would overwrite each other's sessions.toml. Returns false after bringing a running
/// one to the front. One that is still shutting down has no visible window: wait for it instead.
unsafe fn become_only_instance() -> Result<bool> {
    unsafe {
        // owned by this thread, and the handle kept open, until the process ends
        let mutex = CreateMutexW(None, true, w!("Local\\tabtsc_instance"))?;
        if GetLastError() != ERROR_ALREADY_EXISTS {
            return Ok(true);
        }
        let start = Instant::now();
        while start.elapsed() < INSTANCE_WAIT {
            if matches!(WaitForSingleObject(mutex, 100), WAIT_OBJECT_0 | WAIT_ABANDONED) {
                return Ok(true);
            }
            if let Ok(hwnd) = FindWindowW(app::CLASS, None)
                && IsWindowVisible(hwnd).as_bool()
            {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                let _ = SetForegroundWindow(hwnd);
                return Ok(false);
            }
        }
        MessageBoxW(
            None,
            w!("The previous tabtsc has not exited. End tabtsc.exe in Task Manager and try again."),
            w!("tabtsc"),
            MB_OK | MB_ICONWARNING,
        );
        Ok(false)
    }
}

fn main() -> Result<()> {
    unsafe {
        if !become_only_instance()? {
            return Ok(());
        }

        let dir = config::dir();
        let _ = std::fs::create_dir_all(&dir);
        log::init(&dir.join("tabtsc.log"));
        log!("tabtsc {}", about::VERSION);

        OleInitialize(None)?;
        let args: Vec<String> = std::env::args().skip(1).collect();
        app::create(&dir, &args)?;

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if !app::translate(&msg) {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        log!("exit");
        OleUninitialize();
        Ok(())
    }
}
