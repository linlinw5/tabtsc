//! The pictures a session can have. They come from 1Remote (some simplified), side by side in `res/logos.png`.

use std::{cell::RefCell, collections::HashMap, ptr::null_mut};
use windows::Win32::{
    Graphics::GdiPlus::*,
    UI::{
        Controls::{HIMAGELIST, ILC_COLOR32, ImageList_Create, ImageList_ReplaceIcon},
        Shell::SHCreateMemStream,
        WindowsAndMessaging::HICON,
    },
};

/// Names for the config file, in the order of the pictures.
pub const NAMES: [&str; 20] = [
    "desktop", "windows", "linux", "ubuntu", "redhat", "centos", "arch", "raspberrypi", "apple",
    "docker", "nginx", "gitlab", "gitea", "laptop", "phone", "web", "cloud", "home", "code", "folder",
];
pub const DEFAULT: &str = NAMES[0];

static SHEET: &[u8] = include_bytes!("../res/logos.png");
/// Width and height of one picture in the sheet.
const CELL: i32 = 64;
/// PixelFormat32bppARGB, a macro in the C header.
const ARGB: i32 = 0x26200A;

/// Position in `NAMES`; an unknown name gets the default picture.
pub fn index(name: &str) -> usize {
    NAMES.iter().position(|n| *n == name).unwrap_or(0)
}

thread_local! {
    // few sizes are ever asked for, so all are kept until the process ends
    static ICONS: RefCell<HashMap<(usize, i32), HICON>> = RefCell::default();
    static LISTS: RefCell<HashMap<i32, HIMAGELIST>> = RefCell::default();
    static BITMAP: *mut GpBitmap = decode();
}

fn decode() -> *mut GpBitmap {
    let mut bitmap = null_mut();
    unsafe {
        let input = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
        GdiplusStartup(&mut 0, &input, null_mut());
        if let Some(stream) = SHCreateMemStream(Some(SHEET)) {
            GdipCreateBitmapFromStream(&stream, &mut bitmap);
        }
    }
    if bitmap.is_null() {
        crate::log!("the logos cannot be decoded");
    }
    bitmap
}

/// An icon that stays valid; null if something failed, which draws nothing.
pub fn icon(index: usize, size: i32) -> HICON {
    if let Some(i) = ICONS.with_borrow(|m| m.get(&(index, size)).copied()) {
        return i;
    }
    let mut icon = HICON::default();
    let sheet = BITMAP.with(|b| *b);
    if !sheet.is_null() {
        unsafe {
            let (mut small, mut g) = (null_mut(), null_mut());
            GdipCreateBitmapFromScan0(size, size, 0, ARGB, None, &mut small);
            GdipGetImageGraphicsContext(small.cast(), &mut g);
            GdipSetInterpolationMode(g, InterpolationModeHighQualityBicubic);
            GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
            let x = index as i32 * CELL;
            let sheet = sheet.cast();
            GdipDrawImageRectRectI(g, sheet, 0, 0, size, size, x, 0, CELL, CELL, UnitPixel, null_mut(), 0, null_mut());
            GdipDeleteGraphics(g);
            GdipCreateHICONFromBitmap(small, &mut icon);
            GdipDisposeImage(small.cast());
        }
    }
    ICONS.with_borrow_mut(|m| m.insert((index, size), icon));
    icon
}

/// All pictures in the order of `NAMES`. Shared: the controls using it must not destroy it.
pub fn list(size: i32) -> HIMAGELIST {
    if let Some(l) = LISTS.with_borrow(|m| m.get(&size).copied()) {
        return l;
    }
    let list = unsafe { ImageList_Create(size, size, ILC_COLOR32, NAMES.len() as i32, 0) };
    for i in 0..NAMES.len() {
        unsafe { ImageList_ReplaceIcon(list, -1, icon(i, size)) };
    }
    LISTS.with_borrow_mut(|m| m.insert(size, list));
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_has_a_picture() {
        let size = |at: usize| i32::from_be_bytes(SHEET[at..at + 4].try_into().unwrap());
        assert_eq!((size(16), size(20)), (NAMES.len() as i32 * CELL, CELL));
        assert!((0..NAMES.len()).all(|i| !icon(i, 24).is_invalid()));
        assert_eq!(index("linux"), 2);
        assert_eq!(index("no such"), 0);
    }
}
