//! Geometry, hit testing and painting. Everything here is drawn by the main window itself.

use crate::logos;
use windows::{
    Win32::{
        Foundation::{COLORREF, POINT, RECT},
        Graphics::Gdi::*,
        UI::WindowsAndMessaging::{DI_NORMAL, DrawIconEx},
    },
    core::w,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    None,
    Tab(usize),
    Close(usize),
    Add,
    /// Enters or leaves full screen.
    Full,
    Minimize,
    Reconnect,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Light {
    Busy,
    On,
    Off,
}

pub struct TabLook {
    pub title: String,
    pub logo: String,
    pub light: Light,
}

pub struct Scene {
    pub tabs: Vec<TabLook>,
    pub active: Option<usize>,
    pub hot: Hit,
    /// Shown in the content area when no session picture is there.
    pub message: Option<String>,
    pub can_reconnect: bool,
}

pub struct Layout {
    pub client: RECT,
    pub dpi: i32,
    pub count: usize,
    /// No tab bar: the session has the whole window.
    pub bare: bool,
    /// Full screen, which needs a minimize button of our own.
    pub full: bool,
}

const fn rgb(r: u32, g: u32, b: u32) -> COLORREF {
    COLORREF(r | g << 8 | b << 16)
}
const BAR: COLORREF = rgb(0xE9, 0xEB, 0xEE);
const HOVER: COLORREF = rgb(0xDC, 0xDF, 0xE4);
const PAGE: COLORREF = rgb(0xFF, 0xFF, 0xFF);
const TEXT: COLORREF = rgb(0x20, 0x22, 0x26);
const MUTED: COLORREF = rgb(0x6A, 0x70, 0x78);
const ACCENT: COLORREF = rgb(0x1F, 0x6F, 0xEB);
const GREEN: COLORREF = rgb(0x2D, 0xA4, 0x4E);
const AMBER: COLORREF = rgb(0xE0, 0x9B, 0x13);
const GREY: COLORREF = rgb(0xA0, 0xA6, 0xAE);

impl Layout {
    fn px(&self, v: i32) -> i32 {
        v * self.dpi / 96
    }

    /// Size of a separate tab bar that shows all tabs, if `max` allows.
    pub fn floating(max: i32, dpi: i32, count: usize) -> (i32, i32) {
        let px = |v: i32| v * dpi / 96;
        ((px(210) * count as i32 + px(44 + 2 * 36)).min(max), px(36))
    }

    fn bar_height(&self) -> i32 {
        if self.bare { 0 } else { self.px(36) }
    }

    /// The area below the tab bar.
    pub fn content(&self) -> RECT {
        RECT { top: self.bar_height().min(self.client.bottom), ..self.client }
    }

    fn tab_width(&self) -> i32 {
        let room = self.client.right - self.px(44) - self.px(36) * (1 + self.full as i32);
        (room / self.count.max(1) as i32).clamp(self.px(30), self.px(210))
    }

    fn tab(&self, i: usize) -> RECT {
        let w = self.tab_width();
        let left = self.px(4) + w * i as i32;
        RECT { left, top: self.px(4), right: left + w, bottom: self.bar_height() }
    }

    fn close(&self, i: usize) -> RECT {
        let (t, s) = (self.tab(i), self.px(20) | 1); // odd: the cross has a middle
        let top = (t.top + t.bottom - s) / 2;
        let right = t.right - self.px(6);
        RECT { left: right - s, top, right, bottom: top + s }
    }

    /// The button that shows the session list.
    pub fn add(&self) -> RECT {
        let left = self.tab(self.count).left + self.px(4);
        let (top, s) = (self.px(6), self.px(28) | 1); // odd: the plus has a middle
        RECT { left, top, right: left + s, bottom: top + s }
    }

    /// Buttons at the right end, numbered from the right.
    fn corner(&self, i: i32) -> RECT {
        let right = self.client.right - self.px(4) - self.px(36) * i;
        RECT { left: right - self.px(32), top: self.px(4), right, bottom: self.px(32) }
    }

    fn button(&self) -> RECT {
        let c = self.content();
        let (x, y) = ((c.left + c.right) / 2, (c.top + c.bottom) / 2);
        RECT {
            left: x - self.px(60),
            top: y + self.px(24),
            right: x + self.px(60),
            bottom: y + self.px(58),
        }
    }

    pub fn hit(&self, p: POINT, can_reconnect: bool) -> Hit {
        if self.bare {
            return Hit::None;
        }
        let inside = |r: RECT| p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom;
        for i in 0..self.count {
            // narrow tabs keep their whole area for switching
            if inside(self.close(i)) && self.tab_width() >= self.px(60) {
                return Hit::Close(i);
            }
            if inside(self.tab(i)) {
                return Hit::Tab(i);
            }
        }
        if inside(self.add()) {
            Hit::Add
        } else if inside(self.corner(0)) {
            Hit::Full
        } else if self.full && inside(self.corner(1)) {
            Hit::Minimize
        } else if can_reconnect && inside(self.button()) {
            Hit::Reconnect
        } else {
            Hit::None
        }
    }

    /// Paints into `target` through an off-screen bitmap.
    pub unsafe fn paint(&self, target: HDC, font: HFONT, s: &Scene) {
        unsafe {
            let (w, h) = (self.client.right.max(1), self.client.bottom.max(1));
            let dc = CreateCompatibleDC(Some(target));
            let bmp = CreateCompatibleBitmap(target, w, h);
            let old_bmp = SelectObject(dc, bmp.into());
            let old_font = SelectObject(dc, font.into());
            SetBkMode(dc, TRANSPARENT);

            fill(dc, self.client, PAGE);
            fill(dc, RECT { bottom: self.bar_height(), ..self.client }, BAR);

            for (i, t) in s.tabs.iter().enumerate() {
                let rc = self.tab(i);
                let active = s.active == Some(i);
                if active {
                    fill(dc, rc, PAGE);
                    fill(dc, RECT { bottom: rc.top + self.px(2), ..rc }, ACCENT);
                } else if matches!(s.hot, Hit::Tab(h) | Hit::Close(h) if h == i) {
                    fill(dc, rc, HOVER);
                }
                let color = match t.light {
                    Light::Busy => AMBER,
                    Light::On => GREEN,
                    Light::Off => GREY,
                };
                let d = self.px(8);
                let (x, y) = (rc.left + self.px(10), (rc.top + rc.bottom - d) / 2);
                round(dc, RECT { left: x, top: y, right: x + d, bottom: y + d }, d, color);

                let wide = self.tab_width() >= self.px(60);
                let close = self.close(i);
                let right = if wide { close.left } else { rc.right } - self.px(2);
                let mut left = x + d + self.px(7);
                if wide {
                    let s = self.px(16);
                    let icon = logos::icon(logos::index(&t.logo), s);
                    let _ = DrawIconEx(dc, left, (rc.top + rc.bottom - s) / 2, icon, s, s, 0, None, DI_NORMAL);
                    left += s + self.px(6);
                }
                text(
                    dc,
                    &t.title,
                    RECT { left, right, ..rc },
                    if active { TEXT } else { MUTED },
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                );
                if wide {
                    let hot = s.hot == Hit::Close(i);
                    if hot {
                        round(dc, close, self.px(6), GREY);
                    }
                    let c = if hot { PAGE } else { MUTED };
                    self.cross(dc, close, c, false);
                }
            }

            if s.active.is_none() {
                round(dc, self.add(), self.px(6), PAGE);
            } else if s.hot == Hit::Add {
                round(dc, self.add(), self.px(6), HOVER);
            }
            self.cross(dc, self.add(), TEXT, true);

            if s.hot == Hit::Full {
                round(dc, self.corner(0), self.px(6), HOVER);
            }
            self.brackets(dc, self.corner(0), !self.full);
            if self.full {
                let rc = self.corner(1);
                if s.hot == Hit::Minimize {
                    round(dc, rc, self.px(6), HOVER);
                }
                let (x, y) = ((rc.left + rc.right) / 2, (rc.top + rc.bottom) / 2);
                let (r, t) = (self.px(5), self.px(1).max(1));
                fill(dc, RECT { left: x - r, top: y, right: x + r, bottom: y + t }, TEXT);
            }

            if let Some(m) = &s.message {
                let c = self.content();
                let mid = (c.top + c.bottom) / 2;
                let pad = self.px(24);
                // bottom-align multi-line text just above the button
                let mut rc = RECT { left: c.left + pad, right: c.right - pad, top: 0, bottom: 0 };
                let mut wide: Vec<u16> = m.encode_utf16().collect();
                let style = DT_CENTER | DT_WORDBREAK | DT_NOPREFIX;
                let height = DrawTextW(dc, &mut wide, &mut rc, style | DT_CALCRECT);
                let top = (mid - height).max(c.top + self.px(8));
                text(
                    dc,
                    m,
                    RECT { left: c.left + pad, right: c.right - pad, top, bottom: top + height },
                    MUTED,
                    style,
                );
                if s.can_reconnect {
                    let hot = s.hot == Hit::Reconnect;
                    round(dc, self.button(), self.px(6), if hot { rgb(0x1A, 0x5F, 0xCC) } else { ACCENT });
                    text(dc, "Reconnect", self.button(), PAGE, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                }
            }

            let _ = BitBlt(target, 0, 0, w, h, Some(dc), 0, 0, SRCCOPY);
            SelectObject(dc, old_font);
            SelectObject(dc, old_bmp);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(dc);
        }
    }

    /// Four corners of a square, pointing outwards (enter full screen) or inwards (leave it).
    unsafe fn brackets(&self, dc: HDC, rc: RECT, outwards: bool) {
        let (x, y) = ((rc.left + rc.right) / 2, (rc.top + rc.bottom) / 2);
        let (far, near, t) = (self.px(6), self.px(2), self.px(1).max(1));
        let bend = if outwards { far } else { near };
        for (sx, sy) in [(-1, -1), (1, -1), (-1, 1), (1, 1)] {
            let bar = |x1: i32, y1: i32, x2: i32, y2: i32| RECT {
                left: x + (sx * x1).min(sx * x2),
                top: y + (sy * y1).min(sy * y2),
                right: x + (sx * x1).max(sx * x2),
                bottom: y + (sy * y1).max(sy * y2),
            };
            unsafe {
                fill(dc, bar(near, bend, far, bend + t), TEXT);
                fill(dc, bar(bend, near, bend + t, far + if outwards { t } else { 0 }), TEXT);
            }
        }
    }

    unsafe fn cross(&self, dc: HDC, rc: RECT, color: COLORREF, plus: bool) {
        unsafe {
            let pen = CreatePen(PS_SOLID, self.px(1).max(1), color);
            let old = SelectObject(dc, pen.into());
            let (x, y) = ((rc.left + rc.right) / 2, (rc.top + rc.bottom) / 2);
            let r = self.px(if plus { 6 } else { 4 });
            let line = |x1, y1, x2, y2| {
                let _ = MoveToEx(dc, x1, y1, None);
                let _ = LineTo(dc, x2, y2);
            };
            if plus {
                line(x - r, y, x + r + 1, y);
                line(x, y - r, x, y + r + 1);
            } else {
                line(x - r, y - r, x + r + 1, y + r + 1);
                line(x - r, y + r, x + r + 1, y - r - 1);
            }
            SelectObject(dc, old);
            let _ = DeleteObject(pen.into());
        }
    }
}

unsafe fn fill(dc: HDC, rc: RECT, color: COLORREF) {
    unsafe {
        let b = CreateSolidBrush(color);
        FillRect(dc, &rc, b);
        let _ = DeleteObject(b.into());
    }
}

unsafe fn round(dc: HDC, rc: RECT, radius: i32, color: COLORREF) {
    unsafe {
        let brush = CreateSolidBrush(color);
        let pen = CreatePen(PS_SOLID, 1, color);
        let (ob, op) = (SelectObject(dc, brush.into()), SelectObject(dc, pen.into()));
        let _ = RoundRect(dc, rc.left, rc.top, rc.right, rc.bottom, radius, radius);
        SelectObject(dc, ob);
        SelectObject(dc, op);
        let _ = DeleteObject(brush.into());
        let _ = DeleteObject(pen.into());
    }
}

unsafe fn text(dc: HDC, s: &str, mut rc: RECT, color: COLORREF, format: DRAW_TEXT_FORMAT) {
    unsafe {
        SetTextColor(dc, color);
        let mut wide: Vec<u16> = s.encode_utf16().collect();
        DrawTextW(dc, &mut wide, &mut rc, format);
    }
}

pub fn font(dpi: i32) -> HFONT {
    unsafe {
        CreateFontW(
            -(13 * dpi / 96),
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
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hit_test_matches_layout() {
        let l = Layout { client: RECT { left: 0, top: 0, right: 1000, bottom: 700 }, dpi: 144, count: 2, bare: false, full: false };
        let mid = |r: RECT| POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 };
        assert_eq!(l.hit(mid(l.tab(1)), false), Hit::Tab(1));
        assert_eq!(l.hit(mid(l.close(0)), false), Hit::Close(0));
        assert_eq!(l.hit(mid(l.add()), false), Hit::Add);
        assert_eq!(l.hit(mid(l.button()), true), Hit::Reconnect);
        assert_eq!(l.hit(mid(l.button()), false), Hit::None);
        // the + button stays visible with many tabs
        let many = Layout { count: 9, ..l };
        assert!(many.add().right <= many.corner(0).left);
        let full = Layout { full: true, ..many };
        assert!(full.add().right <= full.corner(1).left);
        assert_eq!(full.hit(mid(full.corner(1)), false), Hit::Minimize);
        assert_eq!(full.hit(mid(full.corner(0)), false), Hit::Full);
        assert_eq!(l.hit(mid(l.corner(0)), false), Hit::Full);
        // a floating bar is as wide as its tabs need
        let (w, h) = Layout::floating(5000, 144, 3);
        let bar = Layout { client: RECT { left: 0, top: 0, right: w, bottom: h }, count: 3, ..full };
        assert_eq!(bar.tab_width(), bar.px(210));
        assert!(bar.add().right <= bar.corner(1).left);
        let bare = Layout { bare: true, ..many };
        assert_eq!(bare.content(), bare.client);
        assert_eq!(bare.hit(POINT { x: 20, y: 0 }, false), Hit::None);
    }
}
