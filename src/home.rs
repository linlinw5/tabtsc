//! The page behind the "+" button: searchable session tree plus buttons, made of standard controls.
//!
//! Everything the user does arrives at the main window as `WM_COMMAND` with one of the ids below.
//! Actions started in the tree are posted, so the tree may be rebuilt while handling them.

use crate::{about, config::Session, field, logos, scroll};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::*,
            Input::KeyboardAndMouse::*,
            WindowsAndMessaging::*,
        },
    },
    core::{HSTRING, PCWSTR, PWSTR, Result, w},
};

/// Same as IDOK, which the Enter key produces.
pub const OPEN: usize = 1;
/// Same as IDCANCEL, which the Esc key produces.
pub const ESCAPE: usize = 2;
pub const NEW: usize = 101;
pub const EDIT: usize = 102;
pub const DELETE: usize = 103;
pub const FILE: usize = 104;
pub const COPY: usize = 105;
pub const FORGET: usize = 107;
pub const MENU: usize = 108;
pub const ABOUT: usize = 111;
const SEARCH: usize = 109;
const TREE: usize = 110;

/// Below this many sessions the list is short enough without a "recent" section.
const RECENT_FROM: usize = 8;
const RECENT: &str = "Recent";
/// LPSTR_TEXTCALLBACK: the control asks when it needs the text.
const TEXT_ON_DEMAND: PWSTR = PWSTR(-1isize as *mut u16);
const TEXT: u32 = 0x262220;
const MUTED: u32 = 0x78706A;

/// A headed part of the tree; no title means directly at the root.
#[derive(Debug, PartialEq)]
struct Section {
    title: Option<String>,
    items: Vec<usize>,
}

fn matches(s: &Session, query: &str) -> bool {
    let text = [&s.name, &s.group, &s.host, &s.username, &s.description].map(String::as_str).join("\n").to_lowercase();
    query.to_lowercase().split_whitespace().all(|word| text.contains(word))
}

fn sections(sessions: &[Session], recent: &[String], query: &str) -> Vec<Section> {
    let mut out = Vec::new();
    if query.trim().is_empty() && sessions.len() >= RECENT_FROM {
        let items: Vec<_> =
            recent.iter().filter_map(|k| sessions.iter().position(|s| s.key() == k)).collect();
        if !items.is_empty() {
            out.push(Section { title: Some(RECENT.into()), items });
        }
    }
    let first_group = out.len();
    let mut root = Vec::new();
    for (i, s) in sessions.iter().enumerate().filter(|(_, s)| matches(s, query)) {
        let group = s.group.trim();
        if group.is_empty() {
            root.push(i);
        } else if let Some(g) = out[first_group..].iter_mut().find(|g| g.title.as_deref() == Some(group)) {
            g.items.push(i);
        } else {
            out.push(Section { title: Some(group.into()), items: vec![i] });
        }
    }
    if !root.is_empty() {
        out.push(Section { title: None, items: root });
    }
    out
}

pub struct Home {
    panel: HWND,
    search: HWND,
    tree: HWND,
    scroll: HWND,
    /// Left to right: open, new, edit, delete, file.
    buttons: [HWND; 5],
    /// The version in the corner, which opens the about window.
    about: HWND,
    icons: Cell<HFONT>,
    heads: [HWND; 3],
    rows: RefCell<Vec<Row>>,
    columns: Cell<Columns>,
    titles: RefCell<Vec<String>>,
    collapsed: RefCell<BTreeSet<String>>,
    filling: Cell<bool>,
}

/// What the tree shows of a session.
struct Row {
    name: String,
    host: String,
    description: String,
}

/// Where the columns of the list are, from the left edge of the tree.
#[derive(Clone, Copy, Default)]
struct Columns {
    host: i32,
    description: i32,
    /// The space between two columns.
    gap: i32,
    /// Start of the name of a session without a group.
    name: i32,
    /// How much further right each level of the tree is.
    indent: i32,
}

impl Columns {
    fn new(width: i32, px: impl Fn(i32) -> i32) -> Self {
        let host = (width * 2 / 5).min(px(280));
        let description = host + (width / 4).min(px(160));
        Self { host, description, gap: px(12), name: px(46), indent: px(20) }
    }
}

/// Shortens `text` to `width` pixels, ending in "..." if something is missing.
unsafe fn shorten(dc: HDC, text: &str, width: i32) -> String {
    let wide: Vec<u16> = text.encode_utf16().collect();
    let fitting = |t: &[u16], width: i32| unsafe {
        let (mut n, mut size) = (0, SIZE::default());
        let _ = GetTextExtentExPointW(dc, PCWSTR(t.as_ptr()), t.len() as i32, width.max(0), Some(&mut n), None, &mut size);
        (n as usize, size.cx)
    };
    if wide.is_empty() || fitting(&wide, 0).1 <= width {
        return text.to_string();
    }
    let dots: Vec<u16> = "...".encode_utf16().collect();
    let (mut n, _) = fitting(&wide, width - fitting(&dots, 0).1);
    if n > 0 && (0xD800..0xDC00).contains(&wide[n - 1]) {
        n -= 1; // not half a character
    }
    format!("{}...", String::from_utf16_lossy(&wide[..n]).trim_end())
}

/// Glyph of a button in the icon font of Windows.
fn icon(id: usize) -> Option<u16> {
    Some(match id {
        OPEN => 0xE8AF,   // Remote
        NEW => 0xE710,    // Add
        EDIT => 0xE70F,   // Edit
        DELETE => 0xE74D, // Delete
        FILE => 0xF000,   // a page with text
        _ => return None,
    })
}

/// Windows 11 has the first of these fonts, Windows 10 only the second; the glyphs have the same codes.
unsafe fn icon_font(size: i32) -> HFONT {
    let create = |name: PCWSTR| unsafe {
        CreateFontW(
            -size,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            ANTIALIASED_QUALITY,
            0,
            name,
        )
    };
    let wanted = w!("Segoe Fluent Icons");
    unsafe {
        let font = create(wanted);
        // for a missing font the system silently picks another
        let dc = GetDC(None);
        let old = SelectObject(dc, font.into());
        let mut face = [0u16; 32];
        let n = GetTextFaceW(dc, Some(&mut face)) as usize;
        SelectObject(dc, old);
        ReleaseDC(None, dc);
        if face[..n.saturating_sub(1)] == *wanted.as_wide() {
            return font;
        }
        let _ = DeleteObject(font.into());
    }
    create(w!("Segoe MDL2 Assets"))
}

/// A flat button with its icon or, lacking one, its text in gray; the control itself tracks the mouse, the focus and the keyboard.
unsafe fn paint_button(d: &NMCUSTOMDRAW) {
    unsafe {
        let is = |s: NMCUSTOMDRAW_DRAW_STATE_FLAGS| d.uItemState.contains(s);
        let back = if is(CDIS_DISABLED) {
            0xFFFFFF
        } else if is(CDIS_SELECTED) {
            0xD9D9D9
        } else if is(CDIS_HOT) {
            0xEBEBEB
        } else {
            0xFFFFFF
        };
        let brush = CreateSolidBrush(COLORREF(back));
        FillRect(d.hdc, &d.rc, brush);
        let _ = DeleteObject(brush.into());
        SetBkMode(d.hdc, TRANSPARENT);
        let mut text = [0u16; 32];
        let (label, color) = match icon(d.hdr.idFrom) {
            Some(glyph) => {
                text[0] = glyph;
                (&mut text[..1], if is(CDIS_DISABLED) { 0xB8B8B8 } else { 0x303030 })
            }
            None => {
                let n = GetWindowTextW(d.hdr.hwndFrom, &mut text) as usize;
                (&mut text[..n], MUTED)
            }
        };
        SetTextColor(d.hdc, COLORREF(color));
        let font = SendMessageW(d.hdr.hwndFrom, WM_GETFONT, None, None);
        let old = SelectObject(d.hdc, HGDIOBJ(font.0 as *mut _));
        let mut rc = d.rc;
        DrawTextW(d.hdc, label, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
        SelectObject(d.hdc, old);
        // only when moving with the keyboard, as other buttons do
        let hidden = SendMessageW(d.hdr.hwndFrom, WM_QUERYUISTATE, None, None).0 as u32 & UISF_HIDEFOCUS != 0;
        if is(CDIS_FOCUS) && !hidden {
            let _ = DrawFocusRect(d.hdc, &d.rc);
        }
    }
}

extern "system" fn panel_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_NOTIFY if (*(lp.0 as *const NMHDR)).code == NM_CUSTOMDRAW && (*(lp.0 as *const NMHDR)).idFrom != TREE => {
                let d = &*(lp.0 as *const NMCUSTOMDRAW);
                if d.dwDrawStage != CDDS_PREPAINT {
                    return LRESULT(CDRF_DODEFAULT as isize);
                }
                paint_button(d);
                LRESULT(CDRF_SKIPDEFAULT as isize)
            }
            // the column heads
            WM_CTLCOLORSTATIC => {
                let dc = HDC(wp.0 as *mut _);
                SetTextColor(dc, COLORREF(MUTED));
                SetBkMode(dc, TRANSPARENT);
                LRESULT(GetStockObject(WHITE_BRUSH).0 as isize)
            }
            WM_COMMAND | WM_NOTIFY => match GetParent(hwnd) {
                Ok(main) => SendMessageW(main, msg, Some(wp), Some(lp)),
                Err(_) => LRESULT(0),
            },
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

impl Home {
    pub fn new(main: HWND, collapsed: &[String]) -> Result<Self> {
        unsafe {
            let instance: HINSTANCE = GetModuleHandleW(None)?.into();
            let _ = InitCommonControlsEx(&INITCOMMONCONTROLSEX {
                dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_TREEVIEW_CLASSES | ICC_STANDARD_CLASSES,
            });
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(panel_proc),
                hInstance: instance,
                lpszClassName: w!("tabtsc_home"),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                hbrBackground: HBRUSH(GetStockObject(WHITE_BRUSH).0),
                ..Default::default()
            });
            let make = |parent: HWND, class: PCWSTR, text: PCWSTR, style: u32, ex: WINDOW_EX_STYLE, id: usize| {
                CreateWindowExW(
                    ex,
                    class,
                    text,
                    WS_CHILD | WINDOW_STYLE(style),
                    0,
                    0,
                    0,
                    0,
                    Some(parent),
                    Some(HMENU(id as *mut _)),
                    Some(instance),
                    None,
                )
            };
            let none = WINDOW_EX_STYLE(0);
            let shown = WS_VISIBLE.0 | WS_TABSTOP.0;
            let panel = make(main, w!("tabtsc_home"), PCWSTR::null(), WS_CLIPCHILDREN.0, WS_EX_CONTROLPARENT, 0)?;
            let search = make(
                panel,
                w!("EDIT"),
                PCWSTR::null(),
                shown | ES_AUTOHSCROLL as u32,
                none,
                SEARCH,
            )?;
            field::text_box(search);
            let cue = w!("Search");
            SendMessageW(search, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(cue.as_ptr() as isize)));
            let style = TVS_HASBUTTONS | TVS_LINESATROOT | TVS_SHOWSELALWAYS | TVS_FULLROWSELECT
                | TVS_NOHSCROLL | TVS_INFOTIP;
            let tree = make(panel, WC_TREEVIEWW, w!("Sessions"), shown | style, none, TREE)?;
            let scroll = scroll::new(panel, tree)?;
            let _ = SetWindowTheme(tree, w!("Explorer"), None);
            let ex = TVS_EX_DOUBLEBUFFER as usize;
            SendMessageW(tree, TVM_SETEXTENDEDSTYLE, Some(WPARAM(ex)), Some(LPARAM(ex as isize)));
            let head = |text| make(panel, w!("STATIC"), text, WS_VISIBLE.0, none, 0);
            let heads = [head(w!("Name"))?, head(w!("Address"))?, head(w!("Description"))?];
            let button = |text, id| make(panel, w!("BUTTON"), text, shown, none, id);
            let buttons = [
                button(w!("Connect"), OPEN)?,
                button(w!("New session"), NEW)?,
                button(w!("Edit"), EDIT)?,
                button(w!("Delete"), DELETE)?,
                button(w!("Open sessions.toml"), FILE)?,
            ];
            let version = HSTRING::from(format!("v{}", about::VERSION));
            let about = button(PCWSTR(version.as_ptr()), ABOUT)?;
            // the icons need words; the texts of the buttons serve for these and for screen readers
            let tips = CreateWindowExW(
                WS_EX_TOPMOST,
                TOOLTIPS_CLASSW,
                None,
                WS_POPUP | WINDOW_STYLE(TTS_ALWAYSTIP | TTS_NOPREFIX),
                0,
                0,
                0,
                0,
                Some(panel),
                None,
                Some(instance),
                None,
            )?;
            for b in buttons {
                let mut text = [0u16; 64];
                GetWindowTextW(b, &mut text);
                let tool = TTTOOLINFOW {
                    cbSize: size_of::<TTTOOLINFOW>() as u32,
                    uFlags: TTF_IDISHWND | TTF_SUBCLASS,
                    hwnd: panel,
                    uId: b.0 as usize,
                    lpszText: PWSTR(text.as_mut_ptr()),
                    ..Default::default()
                };
                SendMessageW(tips, TTM_ADDTOOLW, None, Some(LPARAM(&raw const tool as isize)));
            }
            Ok(Self {
                panel,
                search,
                tree,
                scroll,
                buttons,
                about,
                icons: Cell::default(),
                heads,
                rows: RefCell::default(),
                columns: Cell::default(),
                titles: RefCell::default(),
                collapsed: RefCell::new(collapsed.iter().cloned().collect()),
                filling: Cell::new(false),
            })
        }
    }

    pub fn collapsed(&self) -> Vec<String> {
        self.collapsed.borrow().iter().cloned().collect()
    }

    pub fn show(&self, visible: bool) {
        unsafe {
            let _ = ShowWindow(self.panel, if visible { SW_SHOWNA } else { SW_HIDE });
        }
    }

    pub fn focus(&self) {
        unsafe {
            let _ = SetFocus(Some(self.search));
            SendMessageW(self.search, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        }
    }

    pub fn place(&self, rc: RECT, dpi: i32, font: HFONT) {
        let px = |v: i32| v * dpi / 96;
        let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
        let put = |hwnd: HWND, x: i32, y: i32, w: i32, h: i32| unsafe {
            let _ = SetWindowPos(hwnd, None, x, y, w.max(0), h.max(0), SWP_NOZORDER | SWP_NOACTIVATE);
        };
        unsafe {
            for c in [self.search, self.tree, self.about].iter().chain(&self.heads).copied() {
                SendMessageW(c, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
            }
            let icons = icon_font(px(16));
            for b in self.buttons {
                SendMessageW(b, WM_SETFONT, Some(WPARAM(icons.0 as usize)), Some(LPARAM(1)));
            }
            let _ = DeleteObject(self.icons.replace(icons).into());
            SendMessageW(self.tree, TVM_SETITEMHEIGHT, Some(WPARAM(px(28) as usize)), None);
            let images = logos::list(px(20)).0;
            SendMessageW(self.tree, TVM_SETIMAGELIST, Some(WPARAM(TVSIL_NORMAL as usize)), Some(LPARAM(images)));
            SendMessageW(self.tree, TVM_SETINDENT, Some(WPARAM(px(20) as usize)), None);
        }
        put(self.panel, rc.left, rc.top, w, h);
        let width = (w - px(32)).min(px(760));
        let left = (w - width) / 2;
        // one row with the buttons and the search box, then the tree
        let (top, row, edit, step) = (px(12), px(32), px(field::HEIGHT), px(40));
        for (i, b) in self.buttons.iter().enumerate() {
            put(*b, left + step * i as i32, top, px(36), row);
        }
        let free = width - step * self.buttons.len() as i32 - px(8);
        let search = free.min(px(260));
        put(self.search, left + width - search, top + (row - edit) / 2, search, edit);
        field::refresh(self.search);
        let c = Columns::new(width, px);
        self.columns.set(c);
        let (head_top, head) = (top + row + px(10), px(18));
        for (hwnd, x, end) in [
            (self.heads[0], px(24), c.host - c.gap),
            (self.heads[1], c.host, c.description - c.gap),
            (self.heads[2], c.description, width),
        ] {
            put(hwnd, left + x, head_top, end - x, head);
        }
        let tree_top = head_top + head + px(4);
        scroll::place(self.scroll, left, tree_top, width, h - px(36) - tree_top);
        put(self.about, left + width - px(56), h - px(30), px(56), px(22));
        unsafe {
            let _ = RedrawWindow(Some(self.panel), None, None, RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN);
        }
    }

    fn query(&self) -> String {
        unsafe {
            let mut b = vec![0u16; GetWindowTextLengthW(self.search) as usize + 1];
            let n = GetWindowTextW(self.search, &mut b) as usize;
            String::from_utf16_lossy(&b[..n])
        }
    }

    pub fn clear_search(&self) {
        unsafe {
            let _ = SetWindowTextW(self.search, w!(""));
        }
    }

    // ---- tree ----------------------------------------------------------------------------

    /// Rebuilds the tree, keeping the selection if it still matches. A search selects its first
    /// hit, so that Enter opens it.
    pub fn fill(&self, sessions: &[Session], recent: &[String], select: Option<&str>) {
        let query = self.query();
        let searching = !query.trim().is_empty();
        let list = sections(sessions, recent, &query);
        self.filling.set(true);
        unsafe {
            SendMessageW(self.tree, WM_SETREDRAW, Some(WPARAM(0)), None);
            SendMessageW(self.tree, TVM_DELETEITEM, None, Some(LPARAM(TVI_ROOT.0)));
            let row = |s: &Session| Row {
                name: s.name.clone(),
                host: s.host.trim().to_string(),
                description: s.description.clone(),
            };
            *self.rows.borrow_mut() = sessions.iter().map(row).collect();
            let (mut first, mut wanted) = (None, None);
            let mut titles = Vec::new();
            for s in &list {
                let parent = match &s.title {
                    Some(t) => {
                        titles.push(t.clone());
                        self.insert(TVI_ROOT, t, -(titles.len() as isize), "folder")
                    }
                    None => TVI_ROOT,
                };
                for &i in &s.items {
                    let item = &sessions[i];
                    let node = self.insert(parent, "", i as isize, &item.logo);
                    first = first.or(Some(node));
                    if Some(item.key()) == select && wanted.is_none() {
                        wanted = Some(node);
                    }
                }
                let folded = s.title.as_ref().is_some_and(|t| self.collapsed.borrow().contains(t));
                if s.title.is_some() && (searching || !folded) {
                    self.expand(parent);
                }
            }
            *self.titles.borrow_mut() = titles;
            let node = wanted.or(first.filter(|_| searching));
            if let Some(n) = node {
                SendMessageW(self.tree, TVM_SELECTITEM, Some(WPARAM(TVGN_CARET as usize)), Some(LPARAM(n.0)));
            }
            SendMessageW(self.tree, WM_SETREDRAW, Some(WPARAM(1)), None);
            let _ = InvalidateRect(Some(self.tree), None, true);
            scroll::sync(self.scroll);
        }
        self.filling.set(false);
        self.enable_buttons();
    }

    /// Sessions have no text here, `notify` supplies it to fit the column.
    fn insert(&self, parent: HTREEITEM, text: &str, param: isize, logo: &str) -> HTREEITEM {
        let text = HSTRING::from(text);
        let is_group = param < 0;
        let image = logos::index(logo) as i32;
        let item = TVINSERTSTRUCTW {
            hParent: parent,
            hInsertAfter: TVI_LAST,
            Anonymous: TVINSERTSTRUCTW_0 {
                item: TVITEMW {
                    mask: TVIF_TEXT | TVIF_PARAM | TVIF_CHILDREN | TVIF_IMAGE | TVIF_SELECTEDIMAGE,
                    iImage: image,
                    iSelectedImage: image,
                    pszText: if is_group { PWSTR(text.as_ptr().cast_mut()) } else { TEXT_ON_DEMAND },
                    lParam: LPARAM(param),
                    cChildren: TVITEMEXW_CHILDREN(is_group as i32),
                    ..Default::default()
                },
            },
        };
        let r = unsafe { SendMessageW(self.tree, TVM_INSERTITEMW, None, Some(LPARAM(&raw const item as isize))) };
        HTREEITEM(r.0)
    }

    fn expand(&self, node: HTREEITEM) {
        unsafe {
            SendMessageW(self.tree, TVM_EXPAND, Some(WPARAM(TVE_EXPAND.0 as usize)), Some(LPARAM(node.0)));
        }
    }

    /// A session index, or a negative group number.
    fn selected_param(&self) -> Option<isize> {
        unsafe {
            let node = SendMessageW(self.tree, TVM_GETNEXTITEM, Some(WPARAM(TVGN_CARET as usize)), None);
            if node.0 == 0 {
                return None;
            }
            let mut item = TVITEMW { mask: TVIF_PARAM, hItem: HTREEITEM(node.0), ..Default::default() };
            let ok = SendMessageW(self.tree, TVM_GETITEMW, None, Some(LPARAM(&raw mut item as isize)));
            (ok.0 != 0).then_some(item.lParam.0)
        }
    }

    /// Index into the slice last given to `fill`.
    pub fn selected(&self) -> Option<usize> {
        self.selected_param().and_then(|p| usize::try_from(p).ok())
    }

    pub fn selected_group(&self) -> Option<String> {
        let i = self.selected_param().filter(|p| *p < 0)?;
        self.titles.borrow().get((-i - 1) as usize).filter(|t| *t != RECENT).cloned()
    }

    fn enable_buttons(&self) {
        let on = self.selected().is_some();
        for i in [0, 2, 3] {
            unsafe {
                let _ = EnableWindow(self.buttons[i], on);
            }
        }
    }

    /// Where to open the context menu, in screen coordinates.
    pub fn menu_point(&self) -> POINT {
        let mut p = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut p);
        }
        p
    }

    // ---- messages ------------------------------------------------------------------------

    /// Handles a `WM_COMMAND`; returns the action for the main window, or `true` to refill.
    pub fn command(&self, wp: WPARAM, lp: LPARAM) -> (usize, bool) {
        let (id, code) = (wp.0 & 0xFFFF, (wp.0 >> 16) as u32);
        if id == SEARCH {
            return (0, code == EN_CHANGE);
        }
        // Enter arrives as "open" without a control, even when another button has the focus
        if id == OPEN && lp.0 == 0 && code == 0 {
            let focus = unsafe { GetFocus() };
            if let Some(b) = self.buttons.iter().chain([&self.about]).find(|b| **b == focus) {
                return (unsafe { GetDlgCtrlID(*b) } as usize, false);
            }
        }
        (id, false)
    }

    /// The name of a session as far as it fits into its column.
    fn short_name(&self, node: HTREEITEM, name: &str) -> String {
        unsafe {
            let up = SendMessageW(self.tree, TVM_GETNEXTITEM, Some(WPARAM(TVGN_PARENT as usize)), Some(LPARAM(node.0)));
            let c = self.columns.get();
            let left = c.name + if up.0 != 0 { c.indent } else { 0 };
            let dc = GetDC(Some(self.tree));
            let font = SendMessageW(self.tree, WM_GETFONT, None, None);
            let old = SelectObject(dc, HGDIOBJ(font.0 as *mut _));
            let short = shorten(dc, name, c.host - c.gap - left);
            SelectObject(dc, old);
            ReleaseDC(Some(self.tree), dc);
            short
        }
    }

    /// Paints the columns behind the name.
    unsafe fn paint_row(&self, d: &NMCUSTOMDRAW) {
        let rows = self.rows.borrow();
        let Some(row) = usize::try_from(d.lItemlParam.0).ok().and_then(|i| rows.get(i)) else { return };
        let c = self.columns.get();
        unsafe {
            SetBkMode(d.hdc, TRANSPARENT);
            for (text, color, left, right) in [
                (&row.host, TEXT, c.host, c.description - c.gap),
                (&row.description, MUTED, c.description, d.rc.right - c.gap / 2),
            ] {
                if text.is_empty() || right <= left {
                    continue;
                }
                SetTextColor(d.hdc, COLORREF(color));
                let mut rc = RECT { left, right, ..d.rc };
                let mut wide: Vec<u16> = text.encode_utf16().collect();
                let how = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX;
                DrawTextW(d.hdc, &mut wide, &mut rc, how);
            }
        }
    }

    /// Questions of the tree about how to show an item; `None` if this is something else.
    pub fn answer(&self, lp: LPARAM) -> Option<LRESULT> {
        let copy = |text: &str, to: PWSTR, size: i32| unsafe {
            if to.is_null() || size <= 0 {
                return;
            }
            let wide = text.encode_utf16().take(size as usize - 1).chain([0]);
            wide.enumerate().for_each(|(i, u)| *to.0.add(i) = u);
        };
        unsafe {
            let head = &*(lp.0 as *const NMHDR);
            if head.hwndFrom != self.tree {
                return None;
            }
            match head.code {
                NM_CUSTOMDRAW => {
                    let d = &*(lp.0 as *const NMCUSTOMDRAW);
                    if d.dwDrawStage == CDDS_PREPAINT {
                        scroll::sync_later(self.scroll);
                    }
                    Some(LRESULT(match d.dwDrawStage {
                        CDDS_PREPAINT => CDRF_NOTIFYITEMDRAW,
                        CDDS_ITEMPREPAINT if d.lItemlParam.0 >= 0 => CDRF_NOTIFYPOSTPAINT,
                        CDDS_ITEMPOSTPAINT => {
                            self.paint_row(d);
                            CDRF_DODEFAULT
                        }
                        _ => CDRF_DODEFAULT,
                    } as isize))
                }
                TVN_GETDISPINFOW => {
                    let item = &mut (*(lp.0 as *mut NMTVDISPINFOW)).item;
                    let name = self.rows.borrow().get(item.lParam.0 as usize).map(|r| r.name.clone());
                    if let Some(name) = name.filter(|_| item.mask.contains(TVIF_TEXT)) {
                        copy(&self.short_name(item.hItem, &name), item.pszText, item.cchTextMax);
                    }
                    Some(LRESULT(0))
                }
                // everything in full, as the columns may cut it off
                TVN_GETINFOTIPW => {
                    let tip = &*(lp.0 as *const NMTVGETINFOTIPW);
                    if let Some(r) = usize::try_from(tip.lParam.0).ok().and_then(|i| self.rows.borrow().get(i).map(|r| {
                        [&r.name, &r.host, &r.description].map(String::as_str).join("\n").trim_end().to_string()
                    })) {
                        copy(&r, tip.pszText, tip.cchTextMax);
                    }
                    Some(LRESULT(0))
                }
                _ => None,
            }
        }
    }

    pub fn notify(&self, main: HWND, lp: LPARAM) {
        let post = |id: usize| unsafe {
            let _ = PostMessageW(Some(main), WM_COMMAND, WPARAM(id | 1 << 16), LPARAM(0));
        };
        unsafe {
            let head = *(lp.0 as *const NMHDR);
            if head.hwndFrom != self.tree || self.filling.get() {
                return;
            }
            match head.code {
                TVN_SELCHANGEDW => self.enable_buttons(),
                TVN_ITEMEXPANDEDW => {
                    let n = &*(lp.0 as *const NMTREEVIEWW);
                    let i = (-n.itemNew.lParam.0 - 1) as usize;
                    // a search shows everything expanded, which says nothing about the wishes
                    if self.query().trim().is_empty()
                        && let Some(t) = self.titles.borrow().get(i).cloned()
                    {
                        if n.action == NM_TREEVIEW_ACTION(TVE_COLLAPSE.0) {
                            self.collapsed.borrow_mut().insert(t);
                        } else {
                            self.collapsed.borrow_mut().remove(&t);
                        }
                    }
                }
                NM_DBLCLK if self.item_under_cursor().is_some() && self.selected().is_some() => post(OPEN),
                NM_RCLICK => {
                    let node = self.item_under_cursor().unwrap_or_default();
                    SendMessageW(self.tree, TVM_SELECTITEM, Some(WPARAM(TVGN_CARET as usize)), Some(LPARAM(node.0)));
                    post(MENU);
                }
                _ => {}
            }
        }
    }

    fn item_under_cursor(&self) -> Option<HTREEITEM> {
        unsafe {
            let mut hit = TVHITTESTINFO { pt: self.menu_point(), ..Default::default() };
            let _ = ScreenToClient(self.tree, &mut hit.pt);
            let r = SendMessageW(self.tree, TVM_HITTEST, None, Some(LPARAM(&raw mut hit as isize)));
            (r.0 != 0).then_some(HTREEITEM(r.0))
        }
    }

    /// Keyboard handling for the message loop. Returns true if the message is done with.
    pub fn translate(&self, msg: &MSG) -> bool {
        unsafe {
            if !IsWindowVisible(self.panel).as_bool() || !IsChild(self.panel, msg.hwnd).as_bool() {
                return false;
            }
            if msg.message == WM_KEYDOWN {
                let key = VIRTUAL_KEY(msg.wParam.0 as u16);
                // choose a hit without leaving the search box
                if msg.hwnd == self.search && matches!(key, VK_UP | VK_DOWN) {
                    SendMessageW(self.tree, WM_KEYDOWN, Some(msg.wParam), Some(msg.lParam));
                    return true;
                }
                if msg.hwnd == self.tree && key == VK_DELETE && self.selected().is_some() {
                    let _ = PostMessageW(GetParent(self.panel).ok(), WM_COMMAND, WPARAM(DELETE), LPARAM(0));
                    return true;
                }
            }
            IsDialogMessageW(self.panel, msg).as_bool()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(name: &str, group: &str, host: &str) -> Session {
        Session { name: name.into(), group: group.into(), host: host.into(), ..Default::default() }
    }

    #[test]
    fn groups_in_file_order_then_ungrouped() {
        let l = [s("a", "", "1"), s("b", "G", "2"), s("c", "H", "3"), s("d", "G ", "4")];
        let got: Vec<_> = sections(&l, &["a".into()], "").into_iter().map(|x| (x.title, x.items)).collect();
        assert_eq!(got, [(Some("G".into()), vec![1, 3]), (Some("H".into()), vec![2]), (None, vec![0])]);
    }

    #[test]
    fn search_needs_all_words_in_any_field() {
        let l = [s("Web01", "生产", "10.0.0.1"), s("Web02", "测试", "10.0.0.2")];
        let hits = |q| sections(&l, &[], q).into_iter().flat_map(|x| x.items).collect::<Vec<_>>();
        assert_eq!(hits("web"), [0, 1]);
        assert_eq!(hits("  WEB 生产 "), [0]);
        assert_eq!(hits("0.2"), [1]);
        assert!(hits("web 生产 0.2").is_empty());
    }

    #[test]
    fn recent_only_in_long_lists_without_a_search() {
        let mut l: Vec<_> = (0..RECENT_FROM).map(|i| s(&format!("s{i}"), RECENT, "h")).collect();
        let recent = ["s3".to_string(), "gone".into(), "s1".into()];
        let got = sections(&l, &recent, "");
        assert_eq!(got[0].items, [3, 1]);
        // a real group of the same name stays separate
        assert_eq!(got[1].items.len(), RECENT_FROM);
        assert_eq!(sections(&l, &recent, "s").len(), 1);
        l.pop();
        assert_eq!(sections(&l, &recent, "").len(), 1);
    }
}
