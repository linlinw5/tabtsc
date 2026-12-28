//! A slim scroll bar for the session list.
//!
//! The list keeps its own bar, which knows all about scrolling, but is made wider by just that bar
//! and cut off there. This window beside it shows the same state and passes on what the mouse does.

use std::{
    cell::Cell,
    ptr::null_mut,
    result::Result::Ok, // GdiPlus has another one
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{Gdi::*, GdiPlus::*},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::*,
            HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
            Input::KeyboardAndMouse::*,
            WindowsAndMessaging::*,
        },
    },
    core::{Result, w},
};

/// Asks to look at the list again.
const SYNC: u32 = WM_APP;
/// Width of the window, in pixels at 96 dpi. The thumb in it is narrower.
pub const WIDTH: i32 = 12;
const SHORTEST: i32 = 28;

/// What the list says about its scrolling, in its own units.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct View {
    total: i32,
    page: i32,
    pos: i32,
}

impl View {
    /// Top and height of the thumb in a track of `track` pixels; `None` if all is visible.
    fn thumb(self, track: i32, shortest: i32) -> Option<(i32, i32)> {
        let last = self.total - self.page;
        if self.page <= 0 || last <= 0 || track <= shortest {
            return None;
        }
        let height = (track * self.page / self.total).max(shortest);
        Some(((track - height) * self.pos.clamp(0, last) / last, height))
    }

    /// The position that puts the thumb's top nearest to `top`.
    fn at(self, top: i32, track: i32, shortest: i32) -> i32 {
        let Some((_, height)) = self.thumb(track, shortest) else { return self.pos };
        let (free, last) = ((track - height).max(1), self.total - self.page);
        (top.clamp(0, free) * last + free / 2) / free
    }
}

struct State {
    list: HWND,
    /// Size of the visible part of the list.
    size: Cell<(i32, i32)>,
    view: Cell<View>,
    hot: Cell<bool>,
    /// While dragging: where in the thumb the mouse holds it.
    held: Cell<Option<i32>>,
}

/// Creates the bar for `list`, a sibling of it.
pub fn new(parent: HWND, list: HWND) -> Result<HWND> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: instance,
            lpszClassName: w!("tabtsc_scroll"),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        });
        let state = Box::new(State {
            list,
            size: Cell::default(),
            view: Cell::default(),
            hot: Cell::default(),
            held: Cell::default(),
        });
        let bar = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("tabtsc_scroll"),
            None,
            WS_CHILD,
            0,
            0,
            0,
            0,
            Some(parent),
            None,
            Some(instance),
            None,
        )?;
        SetWindowLongPtrW(bar, GWLP_USERDATA, Box::into_raw(state) as isize);
        Ok(bar)
    }
}

/// Puts the list at `x`, `y` with the bar at its right.
pub fn place(bar: HWND, x: i32, y: i32, w: i32, h: i32) {
    unsafe {
        let Some(s) = state(bar) else { return };
        let (w, h) = (w.max(0), h.max(0));
        s.size.set((w, h));
        let _ = SetWindowPos(s.list, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
        SetWindowRgn(s.list, Some(CreateRectRgn(0, 0, w, h)), true);
        let own = WIDTH * GetDpiForWindow(bar) as i32 / 96;
        let _ = SetWindowPos(bar, None, x + w, y, own, h, SWP_NOZORDER | SWP_NOACTIVATE);
        s.sync(bar);
    }
}

/// To be called after the content of the list has changed.
pub fn sync(bar: HWND) {
    unsafe { SendMessageW(bar, SYNC, None, None) };
}

/// To be called when the list paints, which it does whenever it scrolls.
pub fn sync_later(bar: HWND) {
    unsafe {
        let _ = PostMessageW(Some(bar), SYNC, WPARAM(0), LPARAM(0));
    }
}

unsafe fn state<'a>(bar: HWND) -> Option<&'a State> {
    unsafe { (GetWindowLongPtrW(bar, GWLP_USERDATA) as *const State).as_ref() }
}

impl State {
    unsafe fn sync(&self, bar: HWND) {
        unsafe {
            let (w, h) = self.size.get();
            let scrolls = GetWindowLongW(self.list, GWL_STYLE) as u32 & WS_VSCROLL.0 != 0;
            let extra = if scrolls { GetSystemMetricsForDpi(SM_CXVSCROLL, GetDpiForWindow(bar)) } else { 0 };
            let mut rc = RECT::default();
            let _ = GetWindowRect(self.list, &mut rc);
            if rc.right - rc.left != w + extra {
                let _ = SetWindowPos(self.list, None, 0, 0, w + extra, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
            let mut i = SCROLLINFO { cbSize: size_of::<SCROLLINFO>() as u32, fMask: SIF_ALL, ..Default::default() };
            let view = if scrolls && GetScrollInfo(self.list, SB_VERT, &mut i).is_ok() {
                View { total: i.nMax - i.nMin + 1, page: i.nPage as i32, pos: i.nPos - i.nMin }
            } else {
                View::default()
            };
            if self.view.replace(view) != view {
                let shown = view.thumb(h, self.px(bar, SHORTEST)).is_some();
                let _ = ShowWindow(bar, if shown { SW_SHOWNA } else { SW_HIDE });
                let _ = InvalidateRect(Some(bar), None, false);
            }
        }
    }

    fn px(&self, bar: HWND, v: i32) -> i32 {
        v * unsafe { GetDpiForWindow(bar) } as i32 / 96
    }

    /// Moves the top of the thumb to `top`.
    unsafe fn scroll_to(&self, bar: HWND, top: i32) {
        let pos = self.view.get().at(top, self.size.get().1, self.px(bar, SHORTEST));
        if pos != self.view.get().pos {
            // a tree view ignores SB_THUMBPOSITION from others, but its unit is one visible row
            let next = |how: u32, from: isize| unsafe {
                SendMessageW(self.list, TVM_GETNEXTITEM, Some(WPARAM(how as usize)), Some(LPARAM(from))).0
            };
            let row = (0..pos).fold(next(TVGN_ROOT, 0), |row, _| next(TVGN_NEXTVISIBLE, row));
            unsafe {
                SendMessageW(self.list, TVM_SELECTITEM, Some(WPARAM(TVGN_FIRSTVISIBLE as usize)), Some(LPARAM(row)));
                self.sync(bar);
            }
        }
    }

    unsafe fn paint(&self, bar: HWND) {
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let target = BeginPaint(bar, &mut ps);
            let mut rc = RECT::default();
            let _ = GetClientRect(bar, &mut rc);
            let dc = CreateCompatibleDC(Some(target));
            let bitmap = CreateCompatibleBitmap(target, rc.right, rc.bottom);
            let old = SelectObject(dc, bitmap.into());
            FillRect(dc, &rc, HBRUSH(GetStockObject(WHITE_BRUSH).0));
            if let Some((top, height)) = self.view.get().thumb(rc.bottom, self.px(bar, SHORTEST)) {
                let (width, color) = match (self.held.get(), self.hot.get()) {
                    (Some(_), _) => (6, 0xFF7A7F87),
                    (None, true) => (6, 0xFF9AA0A8),
                    (None, false) => (4, 0xFFC9CDD3),
                };
                let width = self.px(bar, width) as f32;
                // a line with round ends
                let (mut g, mut pen) = (null_mut(), null_mut());
                GdipCreateFromHDC(dc, &mut g);
                GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
                GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
                GdipCreatePen1(color, width, UnitPixel, &mut pen);
                GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, DashCapFlat);
                let (x, end) = (rc.right as f32 / 2.0, width / 2.0);
                GdipDrawLine(g, pen, x, top as f32 + end, x, (top + height) as f32 - end);
                GdipDeletePen(pen);
                GdipDeleteGraphics(g);
            }
            let _ = BitBlt(target, 0, 0, rc.right, rc.bottom, Some(dc), 0, 0, SRCCOPY);
            SelectObject(dc, old);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(dc);
            let _ = EndPaint(bar, &ps);
        }
    }

    /// Returns false for messages that are not for us.
    unsafe fn handle(&self, bar: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> bool {
        let y = (lp.0 >> 16) as i16 as i32;
        unsafe {
            match msg {
                SYNC => self.sync(bar),
                WM_PAINT => self.paint(bar),
                WM_ERASEBKGND => {}
                WM_MOUSEMOVE => {
                    if !self.hot.replace(true) {
                        let mut t = TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: bar,
                            dwHoverTime: 0,
                        };
                        let _ = TrackMouseEvent(&mut t);
                        let _ = InvalidateRect(Some(bar), None, false);
                    }
                    if let Some(held) = self.held.get() {
                        self.scroll_to(bar, y - held);
                    }
                }
                WM_LBUTTONDOWN => {
                    let track = self.size.get().1;
                    let Some((top, height)) = self.view.get().thumb(track, self.px(bar, SHORTEST)) else { return true };
                    // beside the thumb: it jumps to the mouse and can be dragged from there
                    let on_thumb = (top..top + height).contains(&y);
                    let held = if on_thumb { y - top } else { height / 2 };
                    self.held.set(Some(held));
                    SetCapture(bar);
                    if !on_thumb {
                        self.scroll_to(bar, y - held);
                    }
                    let _ = InvalidateRect(Some(bar), None, false);
                }
                WM_LBUTTONUP => {
                    let _ = ReleaseCapture();
                }
                WM_CAPTURECHANGED => {
                    self.held.set(None);
                    let _ = InvalidateRect(Some(bar), None, false);
                }
                WM_MOUSELEAVE => {
                    self.hot.set(false);
                    let _ = InvalidateRect(Some(bar), None, false);
                }
                WM_MOUSEWHEEL => {
                    SendMessageW(self.list, msg, Some(wp), Some(lp));
                }
                _ => return false,
            }
        }
        true
    }
}

extern "system" fn proc(bar: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_NCDESTROY {
            let state = SetWindowLongPtrW(bar, GWLP_USERDATA, 0) as *mut State;
            if !state.is_null() {
                drop(Box::from_raw(state));
            }
        } else if let Some(s) = state(bar)
            && s.handle(bar, msg, wp, lp)
        {
            return LRESULT((msg == WM_ERASEBKGND) as isize);
        }
        DefWindowProcW(bar, msg, wp, lp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumb_follows_the_position_and_back() {
        let view = |pos| View { total: 100, page: 20, pos };
        assert_eq!(view(0).thumb(400, 28), Some((0, 80)));
        assert_eq!(view(80).thumb(400, 28), Some((320, 80)));
        for pos in [0, 1, 39, 80] {
            let (top, _) = view(pos).thumb(400, 28).unwrap();
            assert_eq!(view(0).at(top, 400, 28), pos);
        }
        // dragged beyond the ends
        assert_eq!((view(5).at(-50, 400, 28), view(5).at(999, 400, 28)), (0, 80));
    }

    #[test]
    fn long_lists_keep_a_thumb_to_grab_and_short_ones_have_none() {
        let long = View { total: 5000, page: 10, pos: 4990 };
        assert_eq!(long.thumb(300, 28), Some((272, 28)));
        assert_eq!(View { total: 10, page: 10, pos: 0 }.thumb(300, 28), None);
        assert_eq!(View::default().thumb(300, 28), None);
    }
}
