//! Two small dialogs of the session editor: which logo, and which drives.

use crate::{
    config::Drives,
    dialog::{Class, Template},
    logos,
};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
};
use windows::{
    Win32::{
        Foundation::*,
        Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW},
        UI::{Controls::*, HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
    },
    core::{HSTRING, PWSTR},
};

const LIST: i32 = 10;

struct Row {
    text: String,
    on: bool,
}

struct Context {
    title: &'static str,
    rows: Vec<Row>,
    /// Pictures of which one is chosen, instead of rows with check boxes.
    logos: bool,
    /// The index of the chosen picture.
    chosen: Cell<usize>,
    checked: RefCell<Vec<bool>>,
}

/// Returns the name of the chosen logo unless cancelled.
pub fn logo(owner: HWND, current: &str) -> Option<&'static str> {
    let chosen = logos::index(current);
    let rows = logos::NAMES.iter().enumerate().map(|(i, n)| Row { text: n.to_string(), on: i == chosen });
    let c = Context {
        title: "Logo",
        rows: rows.collect(),
        logos: true,
        chosen: Cell::new(chosen),
        checked: RefCell::default(),
    };
    run(owner, &c, 234, 186).then(|| logos::NAMES[c.chosen.get()])
}

/// Returns the chosen drives unless cancelled.
pub fn drives(owner: HWND, current: &Drives) -> Option<Drives> {
    let present = unsafe { GetLogicalDrives() };
    let mut letters: BTreeSet<char> = ('A'..='Z').filter(|c| present >> (*c as u32 - 'A' as u32) & 1 == 1).collect();
    if let Drives::Only { letters: l, .. } = current {
        letters.extend(l); // one that is not plugged in now can still be wanted
    }
    let mut rows: Vec<Row> =
        letters.iter().map(|c| Row { text: describe(*c), on: current.includes(*c) }).collect();
    rows.push(Row { text: "Drives connected later".into(), on: current.later() });
    let c = Context {
        title: "Share local drives",
        rows,
        logos: false,
        chosen: Cell::default(),
        checked: RefCell::default(),
    };
    run(owner, &c, 190, 150).then(|| {
        let on = c.checked.take();
        let (later, on) = on.split_last().unwrap();
        if *later && on.iter().all(|b| *b) {
            Drives::All
        } else {
            Drives::only(letters.iter().zip(on).filter(|(_, on)| **on).map(|(c, _)| *c), *later)
        }
    })
}

fn describe(letter: char) -> String {
    let root = HSTRING::from(format!("{letter}:\\"));
    let what = match unsafe { GetDriveTypeW(&root) } {
        3 => {
            // only asked of fixed drives, others may take long to answer
            let mut name = [0u16; 64];
            let _ = unsafe { GetVolumeInformationW(&root, Some(&mut name), None, None, None, None) };
            let name = String::from_utf16_lossy(&name);
            match name.trim_end_matches('\0') {
                "" => "Local disk".to_string(),
                n => n.to_string(),
            }
        }
        2 => "Removable drive".into(),
        4 => "Network drive".into(),
        5 => "CD or DVD drive".into(),
        6 => "RAM disk".into(),
        _ => "Not connected".into(),
    };
    format!("{letter}:   {what}")
}

fn run(owner: HWND, c: &Context, w: u16, h: u16) -> bool {
    let mut t = Template::new(w, h);
    let tab = WS_TABSTOP.0;
    let style = LVS_SINGLESEL | LVS_SHOWSELALWAYS | if c.logos { LVS_ICON | LVS_AUTOARRANGE } else { LVS_REPORT | LVS_NOCOLUMNHEADER };
    t.item(Class::Other("SysListView32"), c.title, LIST, tab | WS_BORDER.0 | style, [8, 8, w - 16, h - 38]);
    t.item(Class::Button, "OK", IDOK.0, tab | BS_DEFPUSHBUTTON as u32, [w - 114, h - 22, 50, 15]);
    t.item(Class::Button, "Cancel", IDCANCEL.0, tab, [w - 58, h - 22, 50, 15]);
    t.run(owner, Some(proc), c)
}

unsafe fn fill(dialog: HWND, c: &Context) {
    unsafe {
        let _ = SetWindowTextW(dialog, &HSTRING::from(c.title));
        let Ok(list) = GetDlgItem(Some(dialog), LIST) else { return };
        let send = |msg, w: usize, l: isize| SendMessageW(list, msg, Some(WPARAM(w)), Some(LPARAM(l)));
        let px = |v: i32| v * GetDpiForWindow(dialog) as i32 / 96;
        if c.logos {
            let style = GetWindowLongW(list, GWL_STYLE);
            SetWindowLongW(list, GWL_STYLE, style | LVS_SHAREIMAGELISTS as i32);
            send(LVM_SETIMAGELIST, LVSIL_NORMAL as usize, logos::list(px(32)).0);
            send(LVM_SETICONSPACING, 0, (px(76) << 16 | px(71)) as isize);
        } else {
            let ex = LVS_EX_CHECKBOXES | LVS_EX_FULLROWSELECT;
            send(LVM_SETEXTENDEDLISTVIEWSTYLE, ex as usize, ex as isize);
            let column = LVCOLUMNW { mask: LVCF_WIDTH, cx: px(230), ..Default::default() };
            send(LVM_INSERTCOLUMNW, 0, &raw const column as isize);
        }
        for (i, row) in c.rows.iter().enumerate() {
            let text = HSTRING::from(&row.text);
            let item = LVITEMW {
                mask: LVIF_TEXT | LVIF_IMAGE,
                iItem: i as i32,
                iImage: i as i32,
                pszText: PWSTR(text.as_ptr().cast_mut()),
                ..Default::default()
            };
            send(LVM_INSERTITEMW, 0, &raw const item as isize);
            if c.logos {
                if row.on {
                    let s = LIST_VIEW_ITEM_STATE_FLAGS(LVIS_SELECTED.0 | LVIS_FOCUSED.0);
                    let state = LVITEMW { state: s, stateMask: s, ..Default::default() };
                    send(LVM_SETITEMSTATE, i, &raw const state as isize);
                }
            } else {
                // state image 1 is an empty box, 2 a checked one
                let state = LIST_VIEW_ITEM_STATE_FLAGS((1 + row.on as u32) << 12);
                let state = LVITEMW { state, stateMask: LVIS_STATEIMAGEMASK, ..Default::default() };
                send(LVM_SETITEMSTATE, i, &raw const state as isize);
            }
        }
        send(LVM_ENSUREVISIBLE, c.chosen.get(), 0);
    }
}

/// Takes over what is chosen; false if nothing is.
unsafe fn read(dialog: HWND, c: &Context) -> bool {
    unsafe {
        let send = |msg, w: usize, l: isize| SendDlgItemMessageW(dialog, LIST, msg, WPARAM(w), LPARAM(l)).0;
        if c.logos {
            let i = send(LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize);
            c.chosen.set(i.max(0) as usize);
            return i >= 0;
        }
        let on = |i| send(LVM_GETITEMSTATE, i, LVIS_STATEIMAGEMASK.0 as isize) >> 12 == 2;
        *c.checked.borrow_mut() = (0..c.rows.len()).map(on).collect();
        true
    }
}

extern "system" fn proc(dialog: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    unsafe {
        match msg {
            WM_INITDIALOG => {
                SetWindowLongPtrW(dialog, GWLP_USERDATA, lp.0);
                fill(dialog, &*(lp.0 as *const Context));
                1
            }
            WM_NOTIFY => {
                let c = GetWindowLongPtrW(dialog, GWLP_USERDATA) as *const Context;
                let head = &*(lp.0 as *const NMHDR);
                if head.code == NM_DBLCLK && !c.is_null() && (*c).logos {
                    let _ = PostMessageW(Some(dialog), WM_COMMAND, WPARAM(IDOK.0 as usize), LPARAM(0));
                }
                0
            }
            WM_COMMAND => {
                let id = MESSAGEBOX_RESULT((wp.0 & 0xFFFF) as i32);
                let c = GetWindowLongPtrW(dialog, GWLP_USERDATA) as *const Context;
                if id == IDCANCEL || id == IDOK && read(dialog, &*c) {
                    let _ = EndDialog(dialog, id.0 as isize);
                }
                1
            }
            _ => 0,
        }
    }
}
