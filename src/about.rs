//! Version, copyright and licenses.

use windows::{
    Win32::{
        Foundation::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{Controls::*, Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    },
    core::{HRESULT, HSTRING, PCWSTR, w},
};

/// Set in Cargo.toml only.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Put together in build.rs, which also writes it into the properties of the exe.
const COPYRIGHT: &str = env!("COPYRIGHT");

pub fn show(owner: HWND) {
    let title = HSTRING::from(format!("tabtsc {VERSION}"));
    let text = HSTRING::from(format!(
        "{}\n\n{COPYRIGHT}\n\n\
        This is free software under the <a href=\"https://www.gnu.org/licenses/gpl-3.0.html\">GNU GPL, version 3</a>.",
        env!("CARGO_PKG_DESCRIPTION")
    ));
    unsafe {
        let config = TASKDIALOGCONFIG {
            cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
            hwndParent: owner,
            hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
            dwFlags: TDF_ENABLE_HYPERLINKS
                | TDF_ALLOW_DIALOG_CANCELLATION
                | TDF_POSITION_RELATIVE_TO_WINDOW
                | TDF_SIZE_TO_CONTENT,
            dwCommonButtons: TDCBF_CLOSE_BUTTON,
            pszWindowTitle: w!("About tabtsc"),
            // the icon in app.rc
            Anonymous1: TASKDIALOGCONFIG_0 { pszMainIcon: PCWSTR(std::ptr::without_provenance(1)) },
            pszMainInstruction: PCWSTR(title.as_ptr()),
            pszContent: PCWSTR(text.as_ptr()),
            pfCallback: Some(on_event),
            ..Default::default()
        };
        if let Err(e) = TaskDialogIndirect(&config, None, None, None) {
            crate::log!("about: {e}");
        }
    }
}

extern "system" fn on_event(
    dialog: HWND,
    event: TASKDIALOG_NOTIFICATIONS,
    _: WPARAM,
    link: LPARAM,
    _: isize,
) -> HRESULT {
    if event == TDN_HYPERLINK_CLICKED {
        // one of the addresses above
        unsafe { ShellExecuteW(Some(dialog), w!("open"), PCWSTR(link.0 as *const u16), None, None, SW_SHOWNORMAL) };
    }
    S_OK
}
