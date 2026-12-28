//! One Microsoft RDP control (mstscax.dll) inside its own child window.

use crate::{
    config::{Drives, Experience, Session},
    keys::Watch,
    log,
    ole::{self, IMsTscAxEvents, Sink, Site, call, get, get_obj, put},
    resize::Size,
};
use std::cell::{Cell, RefCell};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, RECT},
        System::{Com::*, Ole::*, Variant::VARIANT},
        UI::{
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::{GetFocus, SetFocus},
            WindowsAndMessaging::*,
        },
    },
    core::{BOOL, BSTR, GUID, IUnknown, Interface, Result, w},
};

/// MsRdpClient9NotSafeForScripting: the version that accepts a password from code.
const CLSID_RDP: GUID = GUID::from_u128(0x8B918B82_7985_4C24_89DF_C33AD2BBFBCD);

thread_local! {
    static LIVE: Cell<usize> = const { Cell::new(0) };
}

/// Controls that exist, including any whose teardown is still on the stack.
pub fn live_views() -> usize {
    LIVE.get()
}

pub struct RdpView {
    holder: HWND,
    ctl: IDispatch,
    events: Option<(IConnectionPoint, u32)>,
    keys: RefCell<Option<Watch>>,
}

/// The even-width size the session should have for a holder of this size.
pub fn session_size(w: i32, h: i32) -> Size {
    // the display channel only accepts even widths within 200..=8192
    ((w.clamp(200, 8192) as u32) & !1, h.clamp(200, 8192) as u32)
}

impl RdpView {
    /// Creates the control without connecting. `rc` is relative to `main`.
    pub fn new(main: HWND, id: usize, rc: RECT) -> Result<Self> {
        unsafe {
            let holder = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("tabtsc_holder"),
                None,
                WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                rc.left,
                rc.top,
                rc.right - rc.left,
                rc.bottom - rc.top,
                Some(main),
                None,
                None,
                None,
            )?;
            let ctl: IDispatch = match CoCreateInstance(&CLSID_RDP, None, CLSCTX_INPROC_SERVER) {
                Ok(c) => c,
                Err(e) => {
                    let _ = DestroyWindow(holder);
                    return Err(e);
                }
            };
            LIVE.set(LIVE.get() + 1);
            let mut view = Self { holder, ctl, events: None, keys: RefCell::default() }; // Drop cleans up on any error below

            let ole: IOleObject = view.ctl.cast()?;
            let site: IOleClientSite = Site { holder }.into();
            ole.SetClientSite(&site)?;
            view.ctl.cast::<IPersistStreamInit>()?.InitNew()?;

            let point = view
                .ctl
                .cast::<IConnectionPointContainer>()?
                .FindConnectionPoint(&IMsTscAxEvents::IID)?;
            let sink: IMsTscAxEvents = Sink { main, view: id }.into();
            let cookie = point.Advise(&sink.cast::<IUnknown>()?)?;
            view.events = Some((point, cookie));

            let mut rc = RECT::default();
            GetClientRect(holder, &mut rc)?;
            ole.DoVerb(OLEIVERB_INPLACEACTIVATE.0, std::ptr::null(), &site, 0, holder, &rc)?;
            Ok(view)
        }
    }

    pub fn connect(&self, s: &Session, user: &str, password: &str, size: Size) -> Result<()> {
        let c = &self.ctl;
        let adv = get_obj(c, "AdvancedSettings9")?;
        put(c, "Server", s.host.trim())?;
        put(c, "UserName", user)?;
        put(&adv, "RDPPort", s.port as i32)?;
        put(&adv, "ClearTextPassword", password)?;
        put(&adv, "EnableCredSspSupport", true)?;
        put(&adv, "AuthenticationLevel", s.auth_level as i32)?;
        self.optional("AllowPromptingForCredentials", ole::disallow_prompting(c));
        put(c, "FullScreenTitle", s.name.as_str())?;

        self.set_experience(&adv, s.experience)?;
        put(c, "DesktopWidth", size.0 as i32)?;
        put(c, "DesktopHeight", size.1 as i32)?;
        self.optional("DesktopScaleFactor", ole::put_extended(c, "DesktopScaleFactor", self.scale()));
        self.optional("DeviceScaleFactor", ole::put_extended(c, "DeviceScaleFactor", 100));

        for (name, value) in [
            ("RedirectClipboard", s.redirect_clipboard),
            ("EnableAutoReconnect", true),
            ("GrabFocusOnConnect", false), // a background tab must not steal the focus
            // the disk cache is shared by all sessions of the user; 1Remote ties it to error 4360
            ("BitmapPersistence", false),
            ("DisplayConnectionBar", false), // we show our tabs instead
        ] {
            self.optional(name, put(&adv, name, value));
        }
        // Full screen is entirely our window's business. The control must neither do it by itself
        // nor be told: it reports every change back, late, and following that never settles.
        self.optional("ContainerHandledFullScreen", put(&adv, "ContainerHandledFullScreen", 1));
        self.optional("keepAliveInterval", put(&adv, "keepAliveInterval", 60_000));
        // 0: key combinations stay local, 1: sent to the session while it has the focus
        self.optional(
            "KeyboardHookMode",
            get_obj(c, "SecuredSettings2").and_then(|o| put(&o, "KeyboardHookMode", s.grab_keys as i32)),
        );
        // 0: play here, 2: do not play
        let audio = if s.redirect_audio { 0 } else { 2 };
        self.optional("AudioRedirectionMode", put(&adv, "AudioRedirectionMode", audio));
        self.set_drives(&adv, &s.redirect_drives)?;
        call(c, "Connect", &mut []).map(drop)
    }

    fn set_experience(&self, adv: &IDispatch, e: Experience) -> Result<()> {
        const PLAIN: i32 = 0x01 | 0x02 | 0x04 | 0x08 | 0x20 | 0x40; // no wallpaper, window contents while
        // dragging, menu animations, themes, cursor shadow, cursor blinking
        const SMOOTH: i32 = 0x80 | 0x100; // font smoothing, desktop composition
        let (depth, flags, network) = match e {
            Experience::Auto => return put(&self.ctl, "ColorDepth", 32),
            Experience::Low => (16, PLAIN, 1),            // as over a modem
            Experience::Medium => (16, PLAIN | SMOOTH, 2), // slow broadband
            Experience::High => (32, SMOOTH, 6),          // local network
        };
        put(&self.ctl, "ColorDepth", depth)?;
        // a measured speed would override the choice
        self.optional("BandwidthDetection", put(adv, "BandwidthDetection", false));
        self.optional("NetworkConnectionType", put(adv, "NetworkConnectionType", network as u32));
        self.optional("PerformanceFlags", put(adv, "PerformanceFlags", flags));
        Ok(())
    }

    /// Never shares more than asked for: without a way to choose, nothing is shared.
    fn set_drives(&self, adv: &IDispatch, drives: &Drives) -> Result<()> {
        put(adv, "RedirectDrives", *drives != Drives::Off)?;
        let chosen = ole::select_drives(&self.ctl, |letter| drives.includes(letter), drives.later());
        if let (Err(e), Drives::Only { .. }) = (&chosen, drives) {
            log!("cannot choose drives, sharing none: {e}");
            return put(adv, "RedirectDrives", false);
        }
        self.optional("shared drives", chosen);
        Ok(())
    }

    /// Older controls lack some settings; the connection works without them.
    fn optional(&self, what: &str, r: Result<()>) {
        if let Err(e) = r {
            log!("setting {what} failed: {e}");
        }
    }

    fn scale(&self) -> u32 {
        (unsafe { GetDpiForWindow(self.holder) } * 100 / 96).clamp(100, 500)
    }

    pub fn is_connected(&self) -> bool {
        get(&self.ctl, "Connected").and_then(|v| i32::try_from(&v)).unwrap_or(0) != 0
    }

    /// Asks for a disconnect; `Event::Disconnected` follows once the control is idle.
    pub fn disconnect(&self) -> Result<()> {
        call(&self.ctl, "Disconnect", &mut []).map(drop)
    }

    pub fn resize_session(&self, (w, h): Size) -> Result<()> {
        let v = |n: u32| VARIANT::from(n);
        call(
            &self.ctl,
            "UpdateSessionDisplaySettings",
            &mut [v(w), v(h), v(w), v(h), v(0), v(self.scale()), v(100)],
        )
        .map(drop)
    }

    pub fn set_smart_sizing(&self, on: bool) {
        self.optional(
            "SmartSizing",
            get_obj(&self.ctl, "AdvancedSettings9").and_then(|a| put(&a, "SmartSizing", on)),
        );
    }

    pub fn extended_reason(&self) -> i32 {
        get(&self.ctl, "ExtendedDisconnectReason").and_then(|v| i32::try_from(&v)).unwrap_or(0)
    }

    pub fn describe(&self, reason: i32, extended: i32) -> String {
        call(
            &self.ctl,
            "GetErrorDescription",
            &mut [VARIANT::from(reason as u32), VARIANT::from(extended as u32)],
        )
        .and_then(|v| BSTR::try_from(&v))
        .map(|s| s.to_string().trim().to_string())
        .unwrap_or_default()
    }

    /// Resizes the holder and the control in it.
    pub fn place(&self, rc: RECT) {
        let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
        unsafe {
            let _ = SetWindowPos(self.holder, None, rc.left, rc.top, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
            if let Ok(o) = self.ctl.cast::<IOleInPlaceObject>() {
                let inner = RECT { left: 0, top: 0, right: w, bottom: h };
                let _ = o.SetObjectRects(&inner, &inner);
            }
        }
    }

    pub fn show(&self, visible: bool) {
        unsafe {
            let _ = ShowWindow(self.holder, if visible { SW_SHOWNA } else { SW_HIDE });
        }
    }

    /// The control's window for keyboard and mouse input; it exists some time after connecting.
    fn input(&self) -> HWND {
        unsafe extern "system" fn find(hwnd: HWND, out: LPARAM) -> BOOL {
            unsafe {
                let mut name = [0u16; 32];
                let n = GetClassNameW(hwnd, &mut name) as usize;
                let found = String::from_utf16_lossy(&name[..n]) == "IHWindowClass";
                if found {
                    *(out.0 as *mut HWND) = hwnd;
                }
                BOOL(!found as i32)
            }
        }
        unsafe {
            let mut input = HWND::default();
            let _ = EnumChildWindows(Some(self.holder), Some(find), LPARAM(&raw mut input as isize));
            input
        }
    }

    /// Makes our key combinations work inside the session. Cheap to repeat.
    pub fn watch_keys(&self) {
        let input = self.input();
        if !input.is_invalid() && self.keys.borrow().as_ref().is_none_or(|w| w.input != input) {
            match Watch::new(input) {
                Ok(w) => *self.keys.borrow_mut() = Some(w),
                Err(e) => log!("key combinations will not work in the session: {e}"),
            }
        }
    }

    /// Moves the keyboard focus into the session.
    ///
    /// Focusing the control's outer window forwards to its input window, but only if that exists
    /// already; right after connecting the focus would stay on the outer one and typing would do
    /// nothing. So go for the input window directly.
    pub fn focus(&self) {
        unsafe {
            let input = self.input();
            if !input.is_invalid() {
                if GetFocus() != input {
                    let _ = SetFocus(Some(input));
                }
            } else if let Ok(hwnd) = self.ctl.cast::<IOleWindow>().and_then(|w| w.GetWindow()) {
                let _ = SetFocus(Some(hwnd));
            }
        }
    }
}

/// Only drop a view that is not connected (see `is_connected`): tearing down a live control can
/// deadlock inside mstscax. Teardown also dispatches messages, so other events arrive during it;
/// destroying the main window from one of those would hang for good (see `live_views`).
impl Drop for RdpView {
    fn drop(&mut self) {
        self.keys.take();
        unsafe {
            if let Some((point, cookie)) = self.events.take() {
                let _ = point.Unadvise(cookie);
            }
            if let Ok(o) = self.ctl.cast::<IOleInPlaceObject>() {
                let _ = o.InPlaceDeactivate();
            }
            if let Ok(o) = self.ctl.cast::<IOleObject>() {
                let _ = o.Close(OLECLOSE_NOSAVE);
                let _ = o.SetClientSite(None);
            }
            let _ = DestroyWindow(self.holder);
        }
        LIVE.set(LIVE.get() - 1);
    }
}
