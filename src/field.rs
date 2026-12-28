//! One look for everything that is filled in: text boxes, choices from a list, and buttons that show
//! a value and open a dialog to change it.
//!
//! The controls stay the standard ones; only their border, padding and content are placed here.
//! An edit control always puts its text at the top, so its client area is made just as high as the
//! text and centered. The other two are painted completely.

use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        UI::{Controls::*, HiDpi::GetDpiForWindow, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

/// Height of all fields, in pixels at 96 dpi.
pub const HEIGHT: i32 = 26;
/// From the outer edge to the text.
const PADDING: i32 = 6;
const ARROW: i32 = 20;

/// Takes over the frame of an edit control, which should have no border of its own.
pub fn text_box(edit: HWND) {
    unsafe {
        let _ = SetWindowSubclass(edit, Some(edit_proc), 1, 0);
        SendMessageW(edit, EM_SETMARGINS, Some(WPARAM((EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize)), Some(LPARAM(0)));
        refresh(edit);
    }
}

/// Paints a drop-down list or a button like a text box with an arrow.
pub fn choice(control: HWND) {
    unsafe {
        let _ = SetWindowSubclass(control, Some(choice_proc), 1, 0);
    }
}

/// The same for a combo box that can be typed into: a text box of its own lies in it.
pub fn combo_box(combo: HWND) {
    unsafe {
        let mut i = COMBOBOXINFO { cbSize: size_of::<COMBOBOXINFO>() as u32, ..Default::default() };
        if GetComboBoxInfo(combo, &mut i).is_err() {
            return;
        }
        SendMessageW(i.hwndItem, EM_SETMARGINS, Some(WPARAM((EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize)), Some(LPARAM(0)));
        let mut rc = RECT::default();
        let _ = GetClientRect(combo, &mut rc);
        let (pad, height) = (px(combo, PADDING), text_height(combo));
        let _ = SetWindowPos(
            i.hwndItem,
            None,
            pad,
            (rc.bottom - height) / 2,
            i.rcButton.left - pad,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
        choice(combo);
    }
}

/// To be called after the font of a text box has changed.
pub fn refresh(edit: HWND) {
    let how = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED;
    unsafe {
        let _ = SetWindowPos(edit, None, 0, 0, 0, 0, how);
    }
}

fn px(hwnd: HWND, v: i32) -> i32 {
    v * unsafe { GetDpiForWindow(hwnd) } as i32 / 96
}

unsafe fn text_height(hwnd: HWND) -> i32 {
    unsafe {
        let dc = GetDC(Some(hwnd));
        let old = SelectObject(dc, HGDIOBJ(SendMessageW(hwnd, WM_GETFONT, None, None).0 as *mut _));
        let mut m = TEXTMETRICW::default();
        let _ = GetTextMetricsW(dc, &mut m);
        SelectObject(dc, old);
        ReleaseDC(Some(hwnd), dc);
        m.tmHeight
    }
}

/// White with the border of a combo box, and its arrow if `arrow`.
unsafe fn paint_box(hwnd: HWND, dc: HDC, rc: &RECT, hot: bool, arrow: bool) {
    unsafe {
        FillRect(dc, rc, HBRUSH(GetStockObject(WHITE_BRUSH).0));
        let theme = OpenThemeData(Some(hwnd), w!("COMBOBOX"));
        if theme.is_invalid() {
            FrameRect(dc, rc, HBRUSH(GetStockObject(GRAY_BRUSH).0));
            return;
        }
        let focus = GetFocus();
        let state = if focus == hwnd || IsChild(hwnd, focus).as_bool() {
            CBB_FOCUSED
        } else if hot {
            CBB_HOT
        } else {
            CBB_NORMAL
        };
        let _ = DrawThemeBackground(theme, dc, CP_BORDER.0, state.0, rc, None);
        if arrow {
            let edge = px(hwnd, 1);
            let at = RECT { left: rc.right - px(hwnd, ARROW), top: rc.top + edge, right: rc.right - edge, bottom: rc.bottom - edge };
            let _ = DrawThemeBackground(theme, dc, CP_DROPDOWNBUTTONRIGHT.0, CBXSR_NORMAL.0, &at, None);
        }
        let _ = CloseThemeData(theme);
    }
}

unsafe fn paint_edit_frame(edit: HWND, hot: bool) {
    unsafe {
        let (mut outer, mut inner) = (RECT::default(), RECT::default());
        let _ = GetWindowRect(edit, &mut outer);
        let _ = GetClientRect(edit, &mut inner);
        let mut origin = POINT::default();
        let _ = ClientToScreen(edit, &mut origin);
        let (x, y) = (origin.x - outer.left, origin.y - outer.top);
        let rc = RECT { left: 0, top: 0, right: outer.right - outer.left, bottom: outer.bottom - outer.top };
        let dc = GetWindowDC(Some(edit));
        ExcludeClipRect(dc, x, y, x + inner.right, y + inner.bottom);
        paint_box(edit, dc, &rc, hot, false);
        ReleaseDC(Some(edit), dc);
    }
}

unsafe fn paint_choice(hwnd: HWND, hot: bool) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let target = BeginPaint(hwnd, &mut ps);
        let inner = GetWindow(hwnd, GW_CHILD).ok();
        if let Some(inner) = inner {
            let mut rc = RECT::default();
            let _ = GetWindowRect(inner, &mut rc);
            let mut at = [POINT { x: rc.left, y: rc.top }, POINT { x: rc.right, y: rc.bottom }];
            MapWindowPoints(None, Some(hwnd), &mut at);
            ExcludeClipRect(target, at[0].x, at[0].y, at[1].x, at[1].y);
        }
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let dc = CreateCompatibleDC(Some(target));
        let bitmap = CreateCompatibleBitmap(target, rc.right, rc.bottom);
        let old = SelectObject(dc, bitmap.into());
        paint_box(hwnd, dc, &rc, hot, true);
        let mut at = RECT { left: px(hwnd, PADDING), right: rc.right - px(hwnd, ARROW), ..rc };
        // 0 from a combo box, which does not know the message
        let icon = SendMessageW(hwnd, BM_GETIMAGE, Some(WPARAM(IMAGE_ICON.0 as usize)), None);
        if icon.0 != 0 {
            let size = px(hwnd, 16);
            let _ = DrawIconEx(dc, at.left, (rc.bottom - size) / 2, HICON(icon.0 as *mut _), size, size, 0, None, DI_NORMAL);
            at.left += size + px(hwnd, PADDING);
        }
        let mut text = vec![0u16; GetWindowTextLengthW(hwnd) as usize + 1];
        let n = if inner.is_some() { 0 } else { GetWindowTextW(hwnd, &mut text) as usize };
        let font = SelectObject(dc, HGDIOBJ(SendMessageW(hwnd, WM_GETFONT, None, None).0 as *mut _));
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(GetSysColor(COLOR_WINDOWTEXT)));
        let how = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX;
        DrawTextW(dc, &mut text[..n], &mut at, how);
        SelectObject(dc, font);
        let _ = BitBlt(target, 0, 0, rc.right, rc.bottom, Some(dc), 0, 0, SRCCOPY);
        SelectObject(dc, old);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        let _ = EndPaint(hwnd, &ps);
    }
}

/// Keeps track of the mouse in the subclass data. True if it has just entered or left.
unsafe fn hover(hwnd: HWND, msg: u32, proc: SUBCLASSPROC, hot: usize) -> bool {
    let now = match msg {
        WM_MOUSEMOVE => 1,
        WM_MOUSELEAVE => 0,
        _ => return false,
    };
    if now == hot {
        return false;
    }
    unsafe {
        let _ = SetWindowSubclass(hwnd, proc, 1, now);
        if now == 1 {
            let mut t = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            let _ = TrackMouseEvent(&mut t);
        }
    }
    true
}

extern "system" fn edit_proc(edit: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _: usize, hot: usize) -> LRESULT {
    unsafe {
        match msg {
            // both forms of the parameter begin with the rectangle to change
            WM_NCCALCSIZE => {
                let rc = &mut *(lp.0 as *mut RECT);
                let pad = px(edit, PADDING);
                let spare = (rc.bottom - rc.top - text_height(edit)).max(0);
                rc.top += spare / 2;
                rc.bottom -= spare - spare / 2;
                rc.left += pad;
                rc.right = (rc.right - pad).max(rc.left);
                LRESULT(0)
            }
            WM_NCPAINT => {
                paint_edit_frame(edit, hot != 0);
                LRESULT(0)
            }
            // a click on the padding is one on the text
            WM_NCHITTEST => LRESULT(HTCLIENT as isize),
            _ => {
                let r = DefSubclassProc(edit, msg, wp, lp);
                if hover(edit, msg, Some(edit_proc), hot) {
                    paint_edit_frame(edit, msg == WM_MOUSEMOVE);
                } else if matches!(msg, WM_SETFOCUS | WM_KILLFOCUS) {
                    paint_edit_frame(edit, hot != 0);
                }
                r
            }
        }
    }
}

extern "system" fn choice_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _: usize, hot: usize) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                paint_choice(hwnd, hot != 0);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            _ => {
                let r = DefSubclassProc(hwnd, msg, wp, lp);
                // the control may have painted itself while handling these
                let redraw = matches!(
                    msg,
                    WM_SETFOCUS | WM_KILLFOCUS | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_CAPTURECHANGED | WM_KEYDOWN
                        | WM_KEYUP | WM_SETTEXT | WM_ENABLE | WM_UPDATEUISTATE | BM_SETSTATE | BM_SETSTYLE | BM_SETIMAGE
                        | CB_SETCURSEL | WM_COMMAND
                );
                if hover(hwnd, msg, Some(choice_proc), hot) || redraw {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                r
            }
        }
    }
}
