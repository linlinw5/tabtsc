//! The dialog for adding or changing a session.

use crate::{
    choose,
    config::{Drives, Experience, Session},
    dialog::{Class, Template},
    field, logos,
};
use std::cell::{Cell, RefCell};
use windows::{
    Win32::{
        Foundation::*,
        UI::{Controls::*, HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
    },
    core::{BOOL, HSTRING, w},
};

const NAME: i32 = 10;
const GROUP: i32 = 11;
const HOST: i32 = 12;
const PORT: i32 = 13;
const USER: i32 = 14;
const PASSWORD: i32 = 15;
const CLIPBOARD: i32 = 16;
const DRIVES: i32 = 17;
const KEYS: i32 = 18;
const RECONNECT: i32 = 19;
const AUTH: i32 = 20;
const LOGO: i32 = 21;
const EXPERIENCE: i32 = 22;
const DESCRIPTION: i32 = 23;
const AUDIO: i32 = 24;
/// Centers the text of a label vertically.
const SS_CENTERIMAGE: u32 = 0x200;
/// The label of field `id` is `LABEL + id`.
const LABEL: i32 = 100;
/// Everything that takes the place of a text box, from top to bottom.
const FIELDS: [i32; 11] =
    [NAME, GROUP, DESCRIPTION, LOGO, HOST, PORT, USER, PASSWORD, AUTH, EXPERIENCE, DRIVES];

pub struct Edited {
    pub session: Session,
    /// `None` if left empty.
    pub password: Option<String>,
}

type Save<'a> = &'a dyn Fn(&Edited) -> Result<(), String>;

struct Context<'a> {
    title: &'a str,
    session: &'a Session,
    groups: &'a [String],
    has_password: bool,
    save: Save<'a>,
    // chosen in dialogs of their own
    logo: Cell<&'a str>,
    drives: RefCell<Drives>,
}

fn template() -> Template {
    let tab = WS_TABSTOP.0;
    let field = tab | ES_AUTOHSCROLL as u32;
    let combo = tab | WS_VSCROLL.0;
    let list = combo | CBS_DROPDOWNLIST as u32;
    let mut t = Template::new(272, 314);
    let mut y = 10;
    for (label, class, id, style) in [
        ("Name", Class::Edit, NAME, field),
        ("Group", Class::Combo, GROUP, combo | (CBS_DROPDOWN | CBS_AUTOHSCROLL) as u32),
        ("Description", Class::Edit, DESCRIPTION, field),
        ("Logo", Class::Button, LOGO, tab | BS_LEFT as u32),
        ("Host", Class::Edit, HOST, field),
        ("Port", Class::Edit, PORT, field | ES_NUMBER as u32),
        ("User name", Class::Edit, USER, field),
        ("Password", Class::Edit, PASSWORD, field | ES_PASSWORD as u32),
        ("Invalid certificate", Class::Combo, AUTH, list),
        ("Experience", Class::Combo, EXPERIENCE, list),
        ("Local drives", Class::Button, DRIVES, tab | BS_LEFT as u32),
    ] {
        t.item(Class::Static, label, LABEL + id, SS_CENTERIMAGE, [10, y, 62, 13]);
        let w = if id == PORT { 50 } else { 188 };
        let h = match class {
            Class::Combo => 120, // with its list
            Class::Button => 15,
            _ => 13,
        };
        t.item(class, "", id, style, [74, y, w, h]);
        y += 19;
    }
    for (text, id) in [
        ("Share the clipboard", CLIPBOARD),
        ("Play remote audio", AUDIO),
        ("Send Win, Alt+Tab and similar keys to the session", KEYS),
        ("Reconnect after network failures", RECONNECT),
    ] {
        t.item(Class::Button, text, id, tab | BS_AUTOCHECKBOX as u32, [74, y, 188, 11]);
        y += 14;
    }
    t.item(Class::Button, "Save", IDOK.0, tab | BS_DEFPUSHBUTTON as u32, [156, 292, 50, 15]);
    t.item(Class::Button, "Cancel", IDCANCEL.0, tab, [212, 292, 50, 15]);
    t
}

// ---- dialog ------------------------------------------------------------------------------

/// Shows the dialog. `save` may refuse with a message, which leaves the dialog open.
/// Returns whether it was saved.
pub fn edit(
    owner: HWND,
    title: &str,
    session: &Session,
    groups: &[String],
    has_password: bool,
    save: Save,
) -> bool {
    let context = Context {
        title,
        session,
        groups,
        has_password,
        save,
        logo: Cell::new(&session.logo),
        drives: RefCell::new(session.redirect_drives.clone()),
    };
    template().run(owner, Some(proc), &context)
}

unsafe fn text(dialog: HWND, id: i32) -> String {
    unsafe {
        let Ok(item) = GetDlgItem(Some(dialog), id) else { return String::new() };
        let mut b = vec![0u16; GetWindowTextLengthW(item) as usize + 1];
        let n = GetWindowTextW(item, &mut b) as usize;
        let s = String::from_utf16_lossy(&b[..n]);
        b.fill(0);
        s
    }
}

unsafe fn read(dialog: HWND, c: &Context) -> Result<Edited, (i32, &'static str)> {
    unsafe {
        let trimmed = |id| text(dialog, id).trim().to_string();
        let checked = |id| IsDlgButtonChecked(dialog, id) == BST_CHECKED.0;
        let name = trimmed(NAME);
        if name.is_empty() {
            return Err((NAME, "Enter a name."));
        }
        let host = trimmed(HOST);
        if host.is_empty() {
            return Err((HOST, "Enter a host."));
        }
        let port = trimmed(PORT).parse().ok().filter(|p| *p != 0).ok_or((PORT, "The port must be from 1 to 65535."))?;
        let password = text(dialog, PASSWORD);
        let chosen = |id| SendDlgItemMessageW(dialog, id, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0.max(0) as usize;
        Ok(Edited {
            session: Session {
                id: c.session.id.clone(),
                name,
                group: trimmed(GROUP),
                description: trimmed(DESCRIPTION),
                logo: c.logo.get().into(),
                host,
                port,
                username: trimmed(USER),
                redirect_clipboard: checked(CLIPBOARD),
                redirect_audio: checked(AUDIO),
                redirect_drives: c.drives.borrow().clone(),
                experience: Experience::ALL[chosen(EXPERIENCE).min(3)],
                grab_keys: checked(KEYS),
                auto_reconnect: checked(RECONNECT),
                auth_level: chosen(AUTH).min(2) as u8,
            },
            password: (!password.is_empty()).then_some(password),
        })
    }
}

unsafe fn fill(dialog: HWND, c: &Context) {
    unsafe {
        let s = c.session;
        let _ = SetWindowTextW(dialog, &HSTRING::from(c.title));
        let port = s.port.to_string();
        for g in c.groups {
            let g = HSTRING::from(g);
            SendDlgItemMessageW(dialog, GROUP, CB_ADDSTRING, WPARAM(0), LPARAM(g.as_ptr() as isize));
        }
        for (id, value) in [
            (NAME, &s.name),
            (GROUP, &s.group),
            (DESCRIPTION, &s.description),
            (HOST, &s.host),
            (PORT, &port),
            (USER, &s.username),
        ] {
            let _ = SetDlgItemTextW(dialog, id, &HSTRING::from(value));
        }
        for (id, on) in [
            (CLIPBOARD, s.redirect_clipboard),
            (AUDIO, s.redirect_audio),
            (KEYS, s.grab_keys),
            (RECONNECT, s.auto_reconnect),
        ] {
            let _ = CheckDlgButton(dialog, id, if on { BST_CHECKED } else { BST_UNCHECKED });
        }
        // in the order of the auth_level values and of Experience::ALL
        let auth = [w!("Connect anyway"), w!("Do not connect"), w!("Ask me")];
        let experience = [
            w!("Automatic"),
            w!("Low: 16 bit color, no effects"),
            w!("Medium: 16 bit color, smooth fonts"),
            w!("High: 32 bit color, all effects"),
        ];
        for (id, texts, now) in [
            (AUTH, &auth[..], s.auth_level as usize),
            (EXPERIENCE, &experience[..], s.experience as usize),
        ] {
            for t in texts {
                SendDlgItemMessageW(dialog, id, CB_ADDSTRING, WPARAM(0), LPARAM(t.as_ptr() as isize));
            }
            SendDlgItemMessageW(dialog, id, CB_SETCURSEL, WPARAM(now), LPARAM(0));
        }
        show_choices(dialog, c);
        let cue = if c.has_password { w!("Saved; leave empty to keep it") } else { w!("Leave empty to be asked when connecting") };
        SendDlgItemMessageW(dialog, PASSWORD, EM_SETCUEBANNER, WPARAM(1), LPARAM(cue.as_ptr() as isize));
    }
}

/// Gives all fields the same height, with the labels centered beside them.
unsafe fn align(dialog: HWND) {
    unsafe {
        let height = field::HEIGHT * GetDpiForWindow(dialog) as i32 / 96;
        for id in FIELDS {
            let (Ok(item), Ok(label)) = (GetDlgItem(Some(dialog), id), GetDlgItem(Some(dialog), LABEL + id)) else { continue };
            let size = |h: HWND| {
                let mut rc = RECT::default();
                let _ = GetWindowRect(h, &mut rc);
                (rc.right - rc.left, rc.bottom - rc.top)
            };
            let resize = |h: HWND| {
                let _ = SetWindowPos(h, None, 0, 0, size(h).0, height, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
            };
            resize(label);
            if matches!(id, GROUP | AUTH | EXPERIENCE) {
                // only the inner part of a combo box can be set
                let set = |h: i32| SendMessageW(item, CB_SETITEMHEIGHT, Some(WPARAM(-1isize as usize)), Some(LPARAM(h as isize)));
                set(height);
                set(2 * height - size(item).1);
            } else {
                resize(item);
            }
            match id {
                GROUP => field::combo_box(item),
                LOGO | DRIVES | AUTH | EXPERIENCE => field::choice(item),
                _ => field::text_box(item),
            }
        }
    }
}

/// Puts the chosen logo and drives on their buttons.
unsafe fn show_choices(dialog: HWND, c: &Context) {
    unsafe {
        let index = logos::index(c.logo.get());
        let icon = logos::icon(index, 16 * GetDpiForWindow(dialog) as i32 / 96);
        SendDlgItemMessageW(dialog, LOGO, BM_SETIMAGE, WPARAM(IMAGE_ICON.0 as usize), LPARAM(icon.0 as isize));
        let _ = SetDlgItemTextW(dialog, LOGO, &HSTRING::from(logos::NAMES[index]));
        let _ = SetDlgItemTextW(dialog, DRIVES, &HSTRING::from(c.drives.borrow().describe()));
    }
}

extern "system" fn proc(dialog: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    unsafe {
        match msg {
            WM_INITDIALOG => {
                SetWindowLongPtrW(dialog, GWLP_USERDATA, lp.0);
                align(dialog);
                fill(dialog, &*(lp.0 as *const Context));
                1 // focus on the first field
            }
            WM_COMMAND => {
                let id = MESSAGEBOX_RESULT((wp.0 & 0xFFFF) as i32);
                let clicked = (wp.0 >> 16) as u32 == BN_CLICKED;
                if clicked && (id.0 == LOGO || id.0 == DRIVES) {
                    let c = &*(GetWindowLongPtrW(dialog, GWLP_USERDATA) as *const Context);
                    if id.0 == LOGO {
                        if let Some(name) = choose::logo(dialog, c.logo.get()) {
                            c.logo.set(name);
                        }
                    } else {
                        let now = c.drives.borrow().clone();
                        if let Some(d) = choose::drives(dialog, &now) {
                            *c.drives.borrow_mut() = d;
                        }
                    }
                    show_choices(dialog, c);
                } else if id == IDCANCEL {
                    let _ = EndDialog(dialog, IDCANCEL.0 as isize);
                } else if id == IDOK {
                    let c = &*(GetWindowLongPtrW(dialog, GWLP_USERDATA) as *const Context);
                    let problem = match read(dialog, c) {
                        Err((id, why)) => Some((id, why.to_string())),
                        Ok(e) => (c.save)(&e).err().map(|why| (NAME, why)),
                    };
                    match problem {
                        None => {
                            let _ = EndDialog(dialog, IDOK.0 as isize);
                        }
                        Some((id, why)) => {
                            MessageBoxW(Some(dialog), &HSTRING::from(why), w!("tabtsc"), MB_OK | MB_ICONWARNING);
                            if let Ok(item) = GetDlgItem(Some(dialog), id) {
                                let next = WPARAM(item.0 as usize);
                                SendMessageW(dialog, WM_NEXTDLGCTL, Some(next), Some(LPARAM(BOOL(1).0 as isize)));
                            }
                        }
                    }
                }
                1
            }
            _ => 0,
        }
    }
}
