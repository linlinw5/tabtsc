//! Dialog templates built in memory.

use windows::Win32::{
    Foundation::*,
    UI::WindowsAndMessaging::*,
};

pub enum Class {
    Button,
    Edit,
    Static,
    Combo,
    Other(&'static str),
}

pub struct Template {
    words: Vec<u16>,
    items: u16,
}

impl Template {
    /// Sizes are in dialog units, which follow the font.
    pub fn new(w: u16, h: u16) -> Self {
        let style = WS_POPUP.0
            | WS_CAPTION.0
            | WS_SYSMENU.0
            | (DS_MODALFRAME | DS_SETFONT | DS_CENTER) as u32;
        let mut words = vec![style as u16, (style >> 16) as u16, 0, 0, 0, 0, 0, w, h];
        words.extend([0, 0, 0, 9]); // no menu, default class, title set later, 9 point font
        words.extend("Segoe UI\0".encode_utf16());
        Self { words, items: 0 }
    }

    pub fn item(&mut self, class: Class, text: &str, id: i32, style: u32, [x, y, w, h]: [u16; 4]) {
        if self.words.len() % 2 == 1 {
            self.words.push(0);
        }
        let style = style | WS_CHILD.0 | WS_VISIBLE.0;
        self.words.extend([style as u16, (style >> 16) as u16, 0, 0, x, y, w, h, id as u16]);
        match class {
            Class::Button => self.words.extend([0xFFFF, 0x80]),
            Class::Edit => self.words.extend([0xFFFF, 0x81]),
            Class::Static => self.words.extend([0xFFFF, 0x82]),
            Class::Combo => self.words.extend([0xFFFF, 0x85]),
            Class::Other(name) => self.words.extend(name.encode_utf16().chain([0])),
        }
        self.words.extend(text.encode_utf16());
        self.words.extend([0, 0]);
        self.items += 1;
    }

    /// Runs the dialog and returns whether it ended with IDOK. `param` arrives with `WM_INITDIALOG`.
    pub fn run<T>(mut self, owner: HWND, proc: DLGPROC, param: &T) -> bool {
        self.words[4] = self.items;
        self.words.push(0);
        // double words, which gives the alignment the system asks for
        let data: Vec<u32> =
            self.words.chunks(2).map(|c| c[0] as u32 | (*c.get(1).unwrap_or(&0) as u32) << 16).collect();
        let param = LPARAM(&raw const *param as isize);
        let r = unsafe { DialogBoxIndirectParamW(None, data.as_ptr().cast(), Some(owner), proc, param) };
        r == IDOK.0 as isize
    }
}
