//! Main window: owns the tabs and routes window messages and control events.
//!
//! Win32 and COM calls can re-enter `wndproc`, so no `RefCell` borrow is held across them:
//! copy or take what is needed first.

use crate::{
    about,
    config::{self, Change, Session},
    editor,
    home::{self, Home},
    keys, log,
    ole::{Event, WM_RDP_EVENT},
    rdp::{RdpView, live_views, session_size},
    resize::{Resizer, Step},
    secret,
    state::{self, State as Saved},
    tabbar::{self, Hit, Layout, Light, Scene, TabLook},
};
use std::{
    cell::{Cell, OnceCell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant, SystemTime},
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{
            LibraryLoader::GetModuleHandleW,
            Threading::{GetCurrentProcess, TerminateProcess},
        },
        UI::{
            Controls::WM_MOUSELEAVE,
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::*,
            Shell::ShellExecuteW,
            WindowsAndMessaging::*,
        },
    },
    core::{HSTRING, PCWSTR, Result, w},
};

pub const CLASS: PCWSTR = w!("tabtsc_main");
const TIMER_RESIZE: usize = 1;
const TIMER_CLOSING: usize = 2;
const TIMER_RETRY: usize = 3;
/// Runs in full screen; mouse messages go to the session, so the pointer has to be polled.
const TIMER_BAR: usize = 4;
const BAR_POLL_MS: u32 = 50;
/// Rest at the top edge this long to get the tab bar, so that aiming at something there does not.
const BAR_DWELL: Duration = Duration::from_millis(200);
const BAR_LINGER: Duration = Duration::from_millis(400);
/// How long the bar shows by itself after a switch.
const BAR_PEEK: Duration = Duration::from_millis(1500);
/// Let a window drag or a burst of WM_SIZE end before asking the session to follow.
const RESIZE_DELAY_MS: u32 = 400;
const RESIZE_RETRY_MS: u32 = 1000;
/// How long a closed session may take to disconnect before its control is dropped anyway.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);
/// If the controls still have not let go by then, the process ends itself.
const QUIT_LIMIT: Duration = Duration::from_secs(10);
/// "Logon failure": wrong user name or password.
const DISCONNECT_BAD_CREDENTIALS: i32 = 2055;
/// Name lookup, connect, send, receive, time-out and "socket closed" failures.
const DISCONNECT_NETWORK: [i32; 9] = [260, 264, 516, 520, 772, 1028, 1288, 1796, 2308];
/// Seconds before each new attempt after the network failed; the last one repeats.
const RETRY_DELAYS: [u64; 5] = [3, 5, 10, 20, 30];
const RETRY_LIMIT: u32 = 60;
/// A connection that lasted this long starts the attempts over.
const STABLE: Duration = Duration::from_secs(30);

enum State {
    Connecting,
    Connected,
    Down(String),
}

#[derive(Clone)]
struct Login {
    user: String,
    password: String,
}

struct Tab {
    /// Replaced when the entry is edited; used from the next connection on.
    session: RefCell<Rc<Session>>,
    state: RefCell<State>,
    view: RefCell<Option<Rc<RdpView>>>,
    /// Event source id. Every connection attempt gets a new one, so late events of a previous
    /// control are recognised and ignored.
    view_id: Cell<usize>,
    logged_in: Cell<Option<Instant>>,
    /// The control is reconnecting by itself.
    reviving: Cell<bool>,
    /// Our own reconnecting after it gave up: attempts so far, and when the next one is due.
    tries: Cell<u32>,
    retry_at: Cell<Option<Instant>>,
    resizer: RefCell<Resizer>,
    /// Credentials of this tab, so that a reconnect does not ask again.
    login: RefCell<Option<Login>>,
    /// Store `login` in the credential manager once it has proven correct.
    save_login: Cell<bool>,
    /// Why to ask for credentials even though some are stored.
    ask: RefCell<Option<String>>,
}

/// How long to wait before attempt number `tries` (from 0), or `None` to stay disconnected.
fn retry_delay(reason: i32, extended: i32, tries: u32) -> Option<Duration> {
    let network = extended == 0 && DISCONNECT_NETWORK.contains(&reason);
    let delay = RETRY_DELAYS[(tries as usize).min(RETRY_DELAYS.len() - 1)];
    (network && tries < RETRY_LIMIT).then(|| Duration::from_secs(delay))
}

impl Tab {
    fn session(&self) -> Rc<Session> {
        self.session.borrow().clone()
    }

    fn connected(&self) -> bool {
        matches!(*self.state.borrow(), State::Connected)
    }
}

struct App {
    hwnd: HWND,
    path: PathBuf,
    state_path: PathBuf,
    state: RefCell<Saved>,
    home: Home,
    /// Contents of `path` as of `loaded`, its modification time.
    sessions: RefCell<Rc<Vec<Session>>>,
    loaded: Cell<Option<SystemTime>>,
    /// Style and placement to go back to; set while full screen.
    full: Cell<Option<(isize, WINDOWPLACEMENT)>>,
    /// The tab bar over a full screen session: its window, since when the pointer has been resting
    /// at the edge, and until when it shows (`None`: hidden).
    bar: HWND,
    bar_edge: Cell<Option<Instant>>,
    bar_until: Cell<Option<Instant>>,
    in_menu: Cell<bool>,
    tabs: RefCell<Vec<Rc<Tab>>>,
    active: RefCell<Option<Rc<Tab>>>,
    /// Closed views that are still disconnecting.
    closing: RefCell<Vec<(usize, Rc<RdpView>, Instant)>>,
    /// Disconnected views to drop, one at a time; see `release`.
    released: RefCell<Vec<Rc<RdpView>>>,
    releasing: Cell<bool>,
    next_id: Cell<usize>,
    hot: Cell<Hit>,
    font: Cell<HFONT>,
    in_size_move: Cell<bool>,
    quitting: Cell<bool>,
}

thread_local! {
    static APP: OnceCell<&'static App> = const { OnceCell::new() };
}

/// Creates the window and opens the sessions named on the command line.
pub fn create(dir: &Path, open: &[String]) -> Result<()> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let holder = WNDCLASSW {
            lpfnWndProc: Some(holder_proc),
            hInstance: instance,
            lpszClassName: w!("tabtsc_holder"),
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            ..Default::default()
        };
        RegisterClassW(&holder);
        let main = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hIcon: LoadIconW(Some(instance), PCWSTR(std::ptr::without_provenance(1)))?, // see res/app.rc
            ..Default::default()
        };
        RegisterClassW(&main);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            w!("tabtsc"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            None,
            None,
            Some(instance),
            None,
        )?;
        let dpi = GetDpiForWindow(hwnd) as i32;
        let _ = SetWindowPos(hwnd, None, 0, 0, 1280 * dpi / 96, 800 * dpi / 96, SWP_NOMOVE | SWP_NOZORDER);
        let state_path = dir.join("state.toml");
        let state = Saved::load(&state_path);
        let mut show = SW_SHOWDEFAULT;
        if let Some(w) = state.window {
            let placement = WINDOWPLACEMENT {
                length: size_of::<WINDOWPLACEMENT>() as u32,
                showCmd: SW_HIDE.0 as u32,
                rcNormalPosition: RECT { left: w.left, top: w.top, right: w.right, bottom: w.bottom },
                ..Default::default()
            };
            // also moves it back if that monitor is gone
            let _ = SetWindowPlacement(hwnd, &placement);
            if w.maximized {
                show = SW_SHOWMAXIMIZED;
            }
        }
        let home = Home::new(hwnd, &state.collapsed)?;
        let bar_class = WNDCLASSW {
            style: CS_DBLCLKS | CS_DROPSHADOW,
            lpfnWndProc: Some(bar_proc),
            hInstance: instance,
            lpszClassName: w!("tabtsc_bar"),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        RegisterClassW(&bar_class);
        let bar = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("tabtsc_bar"),
            None,
            WS_POPUP,
            0,
            0,
            0,
            0,
            Some(hwnd),
            None,
            Some(instance),
            None,
        )?;
        let app: &'static App = Box::leak(Box::new(App {
            hwnd,
            path: dir.join("sessions.toml"),
            state_path,
            state: RefCell::new(state),
            home,
            sessions: RefCell::default(),
            loaded: Cell::new(None),
            full: Cell::new(None),
            bar,
            bar_edge: Cell::new(None),
            bar_until: Cell::new(None),
            in_menu: Cell::new(false),
            tabs: RefCell::default(),
            active: RefCell::default(),
            closing: RefCell::default(),
            released: RefCell::default(),
            releasing: Cell::new(false),
            next_id: Cell::new(1),
            hot: Cell::new(Hit::None),
            font: Cell::new(tabbar::font(GetDpiForWindow(hwnd) as i32)),
            in_size_move: Cell::new(false),
            quitting: Cell::new(false),
        }));
        APP.with(|a| a.set(app).ok());
        keys::init(hwnd);
        app.place_active();
        let _ = ShowWindow(hwnd, show);
        let _ = UpdateWindow(hwnd);
        log!("window shown");

        app.load(None);
        app.focus_active();
        for name in open {
            let found = app.sessions().iter().find(|s| s.key() == name || s.name == *name).cloned();
            match found {
                Some(s) => app.open(s),
                None => app.error(&format!("There is no session \"{name}\" in sessions.toml.")),
            }
        }
        Ok(())
    }
}

extern "system" fn holder_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let handled = APP.with(|a| a.get().copied()).and_then(|app| app.message(msg, wp, lp));
    handled.unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wp, lp) })
}

extern "system" fn bar_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let app = APP.with(|a| a.get().copied());
    match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize), // the session keeps the focus
        WM_ERASEBKGND => return LRESULT(1),
        _ if app.is_some_and(|app| app.bar_message(hwnd, msg, lp)) => return LRESULT(0),
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

/// Keyboard handling outside of a session. True if the message needs no dispatching.
pub fn translate(msg: &MSG) -> bool {
    APP.with(|a| a.get().copied()).is_some_and(|app| keys::take(msg) || app.home.translate(msg))
}

fn point(lp: LPARAM) -> POINT {
    POINT { x: lp.0 as i16 as i32, y: (lp.0 >> 16) as i16 as i32 }
}

impl App {
    fn message(&self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        unsafe {
            match msg {
                WM_RDP_EVENT => {
                    let event = *Box::from_raw(lp.0 as *mut Event);
                    self.on_event(wp.0, event);
                }
                WM_ERASEBKGND => return Some(LRESULT(1)),
                _ if self.bar_message(self.hwnd, msg, lp) => {}
                WM_SIZE => {
                    if wp.0 as u32 != SIZE_MINIMIZED {
                        self.place_active();
                        self.repaint();
                        if !self.in_size_move.get() {
                            self.schedule_resize(RESIZE_DELAY_MS);
                        }
                    }
                }
                WM_ENTERSIZEMOVE => self.in_size_move.set(true),
                WM_EXITSIZEMOVE => {
                    self.in_size_move.set(false);
                    self.schedule_resize(RESIZE_DELAY_MS);
                }
                WM_DPICHANGED => {
                    let old = self.font.replace(tabbar::font((wp.0 & 0xFFFF) as i32));
                    let _ = DeleteObject(old.into());
                    if self.full.get().is_some() {
                        self.cover_monitor();
                        return Some(LRESULT(0));
                    }
                    let r = *(lp.0 as *const RECT);
                    let _ = SetWindowPos(
                        self.hwnd,
                        None,
                        r.left,
                        r.top,
                        r.right - r.left,
                        r.bottom - r.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                WM_DISPLAYCHANGE if self.full.get().is_some() => self.cover_monitor(),
                WM_ACTIVATE => {
                    if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE {
                        keys::forget();
                    }
                    return None; // the default sets the focus
                }
                keys::WM_KEY => self.on_hot_key(VIRTUAL_KEY(wp.0 as u16)),
                // DefWindowProc gives the focus to this window on activation; pass it on
                WM_SETFOCUS => {
                    self.load_if_changed();
                    self.focus_active();
                }
                WM_COMMAND => self.command(wp, lp),
                WM_NOTIFY => match self.home.answer(lp) {
                    Some(r) => return Some(r),
                    None => self.home.notify(self.hwnd, lp),
                },
                WM_TIMER => match wp.0 {
                    TIMER_RESIZE => self.on_resize_timer(),
                    TIMER_CLOSING => self.drop_expired(),
                    TIMER_RETRY => self.on_retry_timer(),
                    TIMER_BAR => self.on_bar_timer(),
                    _ => return None,
                },
                // not while a dialog of ours is open
                WM_CLOSE if IsWindowEnabled(self.hwnd).as_bool() => self.quit(),
                WM_CLOSE => {}
                WM_DESTROY => PostQuitMessage(0),
                _ => return None,
            }
            Some(LRESULT(0))
        }
    }

    /// Painting and mouse input of a window with tabs: the main one or the floating bar.
    fn bar_message(&self, hwnd: HWND, msg: u32, lp: LPARAM) -> bool {
        unsafe {
            match msg {
                WM_PAINT => {
                    let mut ps = PAINTSTRUCT::default();
                    let dc = BeginPaint(hwnd, &mut ps);
                    self.layout(hwnd).paint(dc, self.font.get(), &self.scene());
                    let _ = EndPaint(hwnd, &ps);
                }
                WM_MOUSEMOVE => {
                    let hit = self.hit(hwnd, point(lp));
                    if self.hot.replace(hit) != hit {
                        self.repaint();
                    }
                    let mut t = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut t);
                }
                WM_MOUSELEAVE => {
                    self.hot.set(Hit::None);
                    self.repaint();
                }
                WM_LBUTTONDBLCLK if matches!(self.hit(hwnd, point(lp)), Hit::Tab(_)) => self.toggle_full_screen(),
                WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => match self.hit(hwnd, point(lp)) {
                    Hit::Tab(i) => self.activate(self.tab_at(i)),
                    Hit::Add => self.show_home(),
                    Hit::Full => self.toggle_full_screen(),
                    Hit::Minimize => {
                        self.hide_bar();
                        let _ = ShowWindow(self.hwnd, SW_MINIMIZE);
                    }
                    Hit::Reconnect => {
                        if let Some(t) = self.active_tab() {
                            t.tries.set(0);
                            self.connect(&t, true);
                        }
                    }
                    _ => {}
                },
                WM_LBUTTONUP => {
                    if let Hit::Close(i) = self.hit(hwnd, point(lp)) {
                        self.close_at(i);
                    }
                }
                WM_MBUTTONUP => {
                    if let Hit::Tab(i) | Hit::Close(i) = self.hit(hwnd, point(lp)) {
                        self.close_at(i);
                    }
                }
                WM_RBUTTONUP => {
                    if let Hit::Tab(i) | Hit::Close(i) = self.hit(hwnd, point(lp))
                        && let Some(t) = self.tab_at(i)
                    {
                        self.tab_menu(&t);
                    }
                }
                _ => return false,
            }
        }
        true
    }

    /// Ctrl+Alt+Enter, Left or Right.
    fn on_hot_key(&self, key: VIRTUAL_KEY) {
        // not while a menu or a dialog of ours is open
        if self.in_menu.get() || !unsafe { IsWindowEnabled(self.hwnd) }.as_bool() {
            return;
        }
        match key {
            VK_RETURN => self.toggle_full_screen(),
            VK_LEFT => self.switch(false),
            VK_RIGHT => self.switch(true),
            _ => {}
        }
    }

    // ---- small helpers -------------------------------------------------------------------

    /// Whether a session covers the whole screen, with the tabs in the floating bar.
    fn is_bare(&self) -> bool {
        self.full.get().is_some() && self.active_tab().is_some_and(|t| t.connected())
    }

    fn layout(&self, hwnd: HWND) -> Layout {
        let mut client = RECT::default();
        let dpi = unsafe {
            let _ = GetClientRect(hwnd, &mut client);
            GetDpiForWindow(self.hwnd) as i32
        };
        Layout {
            client,
            dpi,
            count: self.tabs.borrow().len(),
            bare: hwnd == self.hwnd && self.is_bare(),
            full: self.full.get().is_some(),
        }
    }

    /// Where the picture of a connected session goes.
    fn picture(&self) -> RECT {
        let layout = self.layout(self.hwnd);
        Layout { bare: layout.full, ..layout }.content()
    }

    fn active_tab(&self) -> Option<Rc<Tab>> {
        self.active.borrow().clone()
    }

    fn is_active(&self, tab: &Rc<Tab>) -> bool {
        self.active.borrow().as_ref().is_some_and(|a| Rc::ptr_eq(a, tab))
    }

    fn tab_at(&self, i: usize) -> Option<Rc<Tab>> {
        self.tabs.borrow().get(i).cloned()
    }

    fn is_open(&self, tab: &Rc<Tab>) -> bool {
        self.tabs.borrow().iter().any(|t| Rc::ptr_eq(t, tab))
    }

    fn hit(&self, hwnd: HWND, p: POINT) -> Hit {
        let down = self.active_tab().is_some_and(|t| matches!(*t.state.borrow(), State::Down(_)));
        self.layout(hwnd).hit(p, down)
    }

    fn repaint(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
        if self.bar_until.get().is_some() {
            self.place_bar();
        }
    }

    fn error(&self, text: &str) {
        log!("error shown: {text}");
        unsafe {
            MessageBoxW(Some(self.hwnd), &HSTRING::from(text), w!("tabtsc"), MB_OK | MB_ICONWARNING);
        }
    }

    fn sessions(&self) -> Rc<Vec<Session>> {
        self.sessions.borrow().clone()
    }

    fn modified(&self) -> Option<SystemTime> {
        std::fs::metadata(&self.path).and_then(|m| m.modified()).ok()
    }

    /// Reads the file and refreshes the list. An unreadable file keeps the sessions known so far.
    fn load(&self, select: Option<&str>) {
        let result = config::load(&self.path);
        self.loaded.set(self.modified()); // before the message, which leads back here
        match result {
            Ok(sessions) => *self.sessions.borrow_mut() = Rc::new(sessions),
            Err(e) => self.error(&format!("Cannot read {}:\n\n{e}", self.path.display())),
        }
        self.fill_home(select);
    }

    /// Picks up changes made in an editor.
    fn load_if_changed(&self) {
        if self.loaded.get().is_some() && self.loaded.get() != self.modified() {
            self.load(None);
        }
    }

    fn fill_home(&self, select: Option<&str>) {
        let sessions = self.sessions();
        let recent = self.state.borrow().recent.clone();
        self.home.fill(&sessions, &recent, select);
    }

    fn scene(&self) -> Scene {
        let tabs = self.tabs.borrow();
        let active = self.active.borrow();
        let (message, can_reconnect) = match active.as_ref().map(|t| (t, t.state.borrow())) {
            None => (None, false), // the session list covers the page
            Some((t, s)) => match &*s {
                State::Connecting => (Some(format!("Connecting to {} ...", t.session().host)), false),
                State::Connected => (None, false),
                State::Down(why) => {
                    let wait = t.retry_at.get().map(|at| {
                        let left = at.saturating_duration_since(Instant::now()).as_secs_f32().ceil();
                        format!("\nReconnecting in {left} s (attempt {})", t.tries.get() + 1)
                    });
                    (Some(format!("{why}{}", wait.unwrap_or_default())), true)
                }
            },
        };
        Scene {
            tabs: tabs
                .iter()
                .map(|t| TabLook {
                    title: t.session().name.clone(),
                    logo: t.session().logo.clone(),
                    light: match *t.state.borrow() {
                        State::Connecting => Light::Busy,
                        State::Connected if t.reviving.get() => Light::Busy,
                        State::Connected => Light::On,
                        State::Down(_) => Light::Off,
                    },
                })
                .collect(),
            active: active.as_ref().and_then(|a| tabs.iter().position(|t| Rc::ptr_eq(a, t))),
            hot: self.hot.get(),
            message,
            can_reconnect,
        }
    }

    // ---- tabs ----------------------------------------------------------------------------

    fn open(&self, session: Session) {
        self.state.borrow_mut().used(session.key());
        let existing = self.tabs.borrow().iter().find(|t| t.session().key() == session.key()).cloned();
        if existing.is_some() {
            return self.activate(existing);
        }
        let tab = Rc::new(Tab {
            session: RefCell::new(Rc::new(session)),
            state: RefCell::new(State::Connecting),
            view: RefCell::default(),
            view_id: Cell::new(0),
            logged_in: Cell::new(None),
            reviving: Cell::new(false),
            tries: Cell::new(0),
            retry_at: Cell::new(None),
            resizer: RefCell::default(),
            login: RefCell::default(),
            save_login: Cell::new(false),
            ask: RefCell::default(),
        });
        self.tabs.borrow_mut().push(tab.clone());
        self.activate(Some(tab.clone()));
        self.connect(&tab, true);
    }

    fn show_home(&self) {
        self.load_if_changed();
        self.home.clear_search();
        self.fill_home(None);
        self.activate(None);
    }

    /// `None` shows the session list.
    fn activate(&self, tab: Option<Rc<Tab>>) {
        let old = self.active.replace(tab.clone());
        let title = match &tab {
            Some(t) => format!("{} - tabtsc", t.session().name),
            None => "tabtsc".into(),
        };
        unsafe {
            let _ = SetWindowTextW(self.hwnd, &HSTRING::from(title));
        }
        // show the new picture before hiding the old one, which avoids a flash
        self.place_active();
        if let Some(old) = old
            && !tab.as_ref().is_some_and(|t| Rc::ptr_eq(t, &old))
            && let Some(v) = old.view.borrow().clone()
        {
            v.show(false);
        }
        self.focus_active();
        self.repaint();
        self.peek_bar();
        self.schedule_resize(RESIZE_DELAY_MS);
    }

    /// The next or previous tab, around the ends. From the session list it is the first or last.
    fn switch(&self, forward: bool) {
        let next = {
            let tabs = self.tabs.borrow();
            let n = tabs.len();
            let now = self.active_tab().and_then(|a| tabs.iter().position(|t| Rc::ptr_eq(&a, t)));
            match (now, n) {
                (_, 0) => return,
                (None, _) => tabs[if forward { 0 } else { n - 1 }].clone(),
                (Some(i), _) => tabs[(i + if forward { 1 } else { n - 1 }) % n].clone(),
            }
        };
        self.activate(Some(next));
    }

    /// Fits the active view to the window and shows it if it has a picture.
    fn place_active(&self) {
        let layout = self.layout(self.hwnd);
        let tab = self.active_tab();
        if tab.is_none() {
            self.home.place(layout.content(), layout.dpi, self.font.get());
        }
        self.home.show(tab.is_none());
        if let Some(t) = tab
            && let Some(v) = t.view.borrow().clone()
        {
            v.place(self.picture());
            v.watch_keys();
            v.show(t.connected());
        }
    }

    fn focus_active(&self) {
        if unsafe { GetForegroundWindow() } != self.hwnd {
            return;
        }
        let Some(t) = self.active_tab() else { return self.home.focus() };
        if t.connected()
            && let Some(v) = t.view.borrow().clone()
        {
            v.focus();
        }
    }

    fn close_at(&self, i: usize) {
        if let Some(t) = self.tab_at(i) {
            self.close(&t);
        }
    }

    fn close(&self, tab: &Rc<Tab>) {
        let next = {
            let mut tabs = self.tabs.borrow_mut();
            let Some(i) = tabs.iter().position(|t| Rc::ptr_eq(t, tab)) else { return };
            tabs.remove(i);
            tabs.get(i).or(tabs.last()).cloned()
        };
        if self.is_active(tab) {
            self.activate(next);
        }
        self.retire(tab);
        self.repaint();
    }

    /// Detaches the tab's control. A live one is asked to disconnect and dropped afterwards.
    fn retire(&self, tab: &Tab) {
        let Some(view) = tab.view.take() else { return };
        view.show(false);
        if view.is_connected() {
            log!("view {}: disconnecting before release", tab.view_id.get());
            self.closing.borrow_mut().push((tab.view_id.get(), view.clone(), Instant::now()));
            if let Err(e) = view.disconnect() {
                log!("disconnect failed: {e}");
            }
            unsafe { SetTimer(Some(self.hwnd), TIMER_CLOSING, 500, None) };
        } else {
            self.release(view);
        }
    }

    /// Drops a view. Dropping dispatches messages, which can lead back here; such nested calls only
    /// queue their view so that teardowns never overlap.
    fn release(&self, view: Rc<RdpView>) {
        self.released.borrow_mut().push(view);
        if self.releasing.replace(true) {
            return;
        }
        loop {
            let next = self.released.borrow_mut().pop();
            let Some(v) = next else { break };
            drop(v);
        }
        self.releasing.set(false);
    }

    fn drop_expired(&self) {
        let expired: Vec<_> =
            self.closing.borrow_mut().extract_if(.., |c| c.2.elapsed() > CLOSE_TIMEOUT).collect();
        for (id, view, _) in expired {
            log!("view {id}: no disconnect event in time, released anyway");
            self.release(view);
        }
        self.after_closing();
    }

    fn after_closing(&self) {
        if !self.closing.borrow().is_empty() {
            return;
        }
        unsafe {
            if !self.quitting.get() {
                let _ = KillTimer(Some(self.hwnd), TIMER_CLOSING);
            } else if live_views() == 0 {
                let _ = DestroyWindow(self.hwnd);
            } else {
                // called from within a teardown: look again once it is done
                SetTimer(Some(self.hwnd), TIMER_CLOSING, 20, None);
            }
        }
    }

    fn quit(&self) {
        if self.quitting.get() {
            return;
        }
        let live = self.tabs.borrow().iter().filter(|t| t.connected()).count();
        if live > 0 {
            let what = if live == 1 { "1 session is".into() } else { format!("{live} sessions are") };
            let text = HSTRING::from(format!("{what} still connected. Exit anyway?"));
            let answer = unsafe {
                MessageBoxW(Some(self.hwnd), &text, w!("tabtsc"), MB_OKCANCEL | MB_ICONQUESTION)
            };
            if answer != IDOK {
                return;
            }
        }
        self.save_state();
        self.quitting.set(true);
        // a control stuck in teardown must not leave an invisible process behind
        std::thread::spawn(|| {
            std::thread::sleep(QUIT_LIMIT);
            log!("still not closed, ending the process");
            unsafe {
                let _ = TerminateProcess(GetCurrentProcess(), 1);
            }
        });
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_BAR);
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        self.hide_bar();
        self.active.take();
        for t in self.tabs.take() {
            self.retire(&t);
        }
        self.after_closing();
    }

    fn save_state(&self) {
        let placement = self.full.get().map(|f| f.1).unwrap_or_else(|| self.placement());
        let r = placement.rcNormalPosition;
        let mut state = self.state.borrow_mut();
        state.window = Some(state::Window {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
            // a minimized window remembers whether it was maximized
            maximized: placement.showCmd == SW_SHOWMAXIMIZED.0 as u32
                || placement.showCmd == SW_SHOWMINIMIZED.0 as u32
                    && placement.flags.contains(WPF_RESTORETOMAXIMIZED),
        });
        state.collapsed = self.home.collapsed();
        state.save(&self.state_path);
    }

    // ---- full screen ---------------------------------------------------------------------

    fn placement(&self) -> WINDOWPLACEMENT {
        let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        unsafe {
            let _ = GetWindowPlacement(self.hwnd, &mut p);
        }
        p
    }

    fn toggle_full_screen(&self) {
        match self.full.get() {
            Some(_) => self.leave_full_screen(),
            None => self.enter_full_screen(),
        }
    }

    fn enter_full_screen(&self) {
        if self.full.get().is_some() {
            return;
        }
        unsafe {
            let style = GetWindowLongPtrW(self.hwnd, GWL_STYLE);
            self.full.set(Some((style, self.placement())));
            let bare = style & !((WS_OVERLAPPEDWINDOW | WS_MAXIMIZE).0 as isize);
            SetWindowLongPtrW(self.hwnd, GWL_STYLE, bare);
            SetTimer(Some(self.hwnd), TIMER_BAR, BAR_POLL_MS, None);
        }
        self.cover_monitor();
        self.focus_active();
        self.peek_bar();
    }

    fn cover_monitor(&self) {
        let r = self.monitor();
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOP), r.left, r.top, w, h, SWP_FRAMECHANGED);
        }
        self.place_active();
    }

    fn monitor(&self) -> RECT {
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        unsafe {
            let _ = GetMonitorInfoW(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST), &mut info);
        }
        info.rcMonitor
    }

    fn leave_full_screen(&self) {
        let Some((style, placement)) = self.full.take() else { return };
        self.hide_bar();
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_BAR);
            SetWindowLongPtrW(self.hwnd, GWL_STYLE, style);
            let _ = SetWindowPlacement(self.hwnd, &placement);
            let _ = SetWindowPos(
                self.hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED,
            );
        }
        self.place_active();
        self.repaint();
        self.focus_active();
    }

    // ---- floating tab bar ----------------------------------------------------------------

    /// At the middle of the top edge: the corners are where maximized remote windows have their
    /// close button and tabs.
    fn bar_rect(&self) -> RECT {
        let m = self.monitor();
        let dpi = unsafe { GetDpiForWindow(self.hwnd) } as i32;
        let (w, h) = Layout::floating((m.right - m.left) * 7 / 10, dpi, self.tabs.borrow().len());
        let left = (m.left + m.right - w) / 2;
        RECT { left, top: m.top, right: left + w, bottom: m.top + h }
    }

    fn place_bar(&self) {
        let r = self.bar_rect();
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        unsafe {
            let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
            let _ = SetWindowPos(self.bar, Some(HWND_TOP), r.left, r.top, w, h, flags);
            let _ = InvalidateRect(Some(self.bar), None, false);
        }
    }

    fn show_bar(&self, time: Duration) {
        self.bar_until.set(Some(Instant::now() + time));
        self.place_bar();
    }

    fn hide_bar(&self) {
        self.bar_edge.set(None);
        if self.bar_until.take().is_some() {
            self.hot.set(Hit::None);
            unsafe {
                let _ = ShowWindow(self.bar, SW_HIDE);
            }
        }
    }

    /// Shows which tab is active now.
    fn peek_bar(&self) {
        if self.is_bare() {
            self.show_bar(BAR_PEEK);
        }
    }

    fn on_bar_timer(&self) {
        let now = Instant::now();
        let mut p = POINT::default();
        let pressed = unsafe {
            if self.in_menu.get() {
                return;
            }
            // pages other than a session have the tabs in the window itself
            if !self.is_bare() || GetForegroundWindow() != self.hwnd || GetCursorPos(&mut p).is_err() {
                return self.hide_bar();
            }
            [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].iter().any(|k| GetAsyncKeyState(k.0 as i32) < 0)
        };
        let r = self.bar_rect();
        let across = p.x >= r.left && p.x < r.right;
        match self.bar_until.get() {
            Some(until) => {
                if across && p.y >= r.top && p.y < r.bottom + (r.bottom - r.top) / 4 {
                    self.bar_until.set(Some(until.max(now + BAR_LINGER)));
                } else if now >= until {
                    self.hide_bar();
                }
            }
            None if across && p.y == r.top && !pressed => {
                let since = self.bar_edge.get().unwrap_or(now);
                self.bar_edge.set(Some(since));
                if now - since >= BAR_DWELL {
                    self.show_bar(BAR_LINGER);
                }
            }
            None => self.bar_edge.set(None),
        }
    }

    // ---- connection ----------------------------------------------------------------------

    /// `ask` allows a prompt for credentials; automatic attempts must not show one.
    fn connect(&self, tab: &Rc<Tab>, ask: bool) {
        self.retire(tab);
        tab.logged_in.set(None);
        tab.reviving.set(false);
        tab.retry_at.set(None);
        *tab.state.borrow_mut() = State::Connecting;
        self.repaint();
        if let Err(why) = self.try_connect(tab, ask) {
            log!("{}: not connected: {why}", tab.session().name);
            *tab.state.borrow_mut() = State::Down(why);
            self.retire(tab);
        }
        self.repaint();
    }

    fn try_connect(&self, tab: &Rc<Tab>, ask: bool) -> std::result::Result<(), String> {
        let login = self.login(tab, ask)?;
        let s = &*tab.session();
        // the prompt runs a message loop, during which the tab may have been closed or restarted
        if !self.is_open(tab) || tab.view.borrow().is_some() {
            return Ok(());
        }
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        let rc = self.picture();
        let size = session_size(rc.right - rc.left, rc.bottom - rc.top);
        let view = RdpView::new(self.hwnd, id, rc).map_err(|e| format!("Cannot create the RDP control: {e}"))?;
        tab.view_id.set(id);
        *tab.view.borrow_mut() = Some(Rc::new(view));
        *tab.resizer.borrow_mut() = Resizer::new(size);
        log!("view {id}: connecting {} at {size:?}", s.name);
        let view = tab.view.borrow().clone().unwrap();
        view.connect(s, &login.user, &login.password, size).map_err(|e| format!("Cannot connect: {e}"))
    }

    fn login(&self, tab: &Tab, ask: bool) -> std::result::Result<Login, String> {
        let s = &*tab.session();
        let mut note = tab.ask.take();
        if note.is_none() {
            if let Some(l) = tab.login.borrow().clone() {
                return Ok(l);
            }
            match secret::load(&s.account(&s.username)) {
                Ok(Some(password)) => return Ok(Login { user: s.username.clone(), password }),
                Ok(None) => {}
                Err(e) => note = Some(format!("The saved password cannot be read, please enter it again ({e})")),
            }
        }
        if !ask {
            return Err("A password is needed".into());
        }
        let user = tab.login.borrow().as_ref().map_or(s.username.clone(), |l| l.user.clone());
        let note = note.unwrap_or_else(|| "Enter the user name and password for the remote computer".into());
        let c = secret::prompt(self.hwnd, &s.name, &user, &note)
            .map_err(|e| format!("Cannot show the sign-in window: {e}"))?
            .ok_or("Cancelled")?;
        let login = Login { user: c.user, password: c.password };
        *tab.login.borrow_mut() = Some(login.clone());
        tab.save_login.set(c.save);
        Ok(login)
    }

    fn save_login(&self, tab: &Tab) {
        if !tab.save_login.replace(false) {
            return;
        }
        let Some(l) = tab.login.borrow().clone() else { return };
        let s = &*tab.session();
        let r = secret::store(&s.account(&l.user), &l.password)
            .map_err(|e| e.to_string())
            .and_then(|()| config::apply(&self.path, Change::Login { key: s.key(), user: &l.user }));
        if let Err(e) = r {
            self.error(&format!("The password was not saved: {e}"));
        }
        self.load_if_changed(); // the user name may be new
    }

    fn on_event(&self, id: usize, event: Event) {
        log!("view {id}: {event:?}");
        if matches!(event, Event::Disconnected(_)) {
            let gone: Vec<_> = self.closing.borrow_mut().extract_if(.., |c| c.0 == id).collect();
            if !gone.is_empty() {
                gone.into_iter().for_each(|c| self.release(c.1));
                return self.after_closing();
            }
        }
        let tab = self.tabs.borrow().iter().find(|t| t.view_id.get() == id).cloned();
        let Some(tab) = tab else { return };
        let Some(view) = tab.view.borrow().clone() else { return };

        match event {
            Event::Connected => {
                *tab.state.borrow_mut() = State::Connected;
                tab.reviving.set(false);
                if self.is_active(&tab) {
                    self.place_active();
                    self.focus_active();
                }
            }
            Event::LoginComplete => {
                tab.logged_in.set(Some(Instant::now()));
                tab.reviving.set(false);
                self.schedule_resize(RESIZE_DELAY_MS);
                if self.is_active(&tab) {
                    self.focus_active();
                }
                self.save_login(&tab);
            }
            Event::SizeChanged(w, h) => {
                tab.resizer.borrow_mut().reported((w, h));
                if self.is_active(&tab) {
                    self.schedule_resize(RESIZE_RETRY_MS);
                }
            }
            Event::Disconnected(reason) => {
                let extended = view.extended_reason();
                let text = view.describe(reason, extended);
                log!("view {id}: reason {reason}, extended {extended}: {text}");
                drop(view);
                let ended = tab.view.take();
                ended.into_iter().for_each(|v| self.release(v));
                // 2 and 3 are ended by the remote side; these extended codes mean sign-out or
                // disconnect chosen by the user, unlike idle timeout, takeover or refusal
                let by_user = matches!(reason, 2 | 3) && matches!(extended, 0 | 1 | 2 | 11 | 12);
                let was_in = tab.logged_in.take();
                tab.reviving.set(false);
                if was_in.is_some() && by_user {
                    return self.close(&tab);
                }
                // only what the server has refused, or may have, is asked for again
                if was_in.is_none() && !DISCONNECT_NETWORK.contains(&reason) {
                    tab.login.take();
                    tab.save_login.set(false);
                }
                if reason == DISCONNECT_BAD_CREDENTIALS {
                    *tab.ask.borrow_mut() = Some("Wrong user name or password, please try again".into());
                }
                let text = match reason {
                    1 if was_in.is_some() => "Disconnected".into(),
                    // a local cancel, e.g. of the certificate warning; described as "internal error"
                    1 => "Connection cancelled".into(),
                    DISCONNECT_BAD_CREDENTIALS => "Wrong user name or password".into(),
                    _ if text.is_empty() => "Disconnected".into(),
                    _ => text,
                };
                *tab.state.borrow_mut() = State::Down(format!("{text}\n(code {reason}/{extended})"));
                if was_in.is_some_and(|t| t.elapsed() > STABLE) {
                    tab.tries.set(0);
                }
                // a first connection that fails is more likely a wrong address than a bad network
                let lost = was_in.is_some() || tab.tries.get() > 0;
                if lost
                    && tab.session().auto_reconnect
                    && let Some(delay) = retry_delay(reason, extended, tab.tries.get())
                {
                    tab.retry_at.set(Some(Instant::now() + delay));
                    unsafe { SetTimer(Some(self.hwnd), TIMER_RETRY, 500, None) };
                }
            }
            Event::FatalError(_) | Event::LogonError(_) => {}
            Event::AutoReconnecting(_) => tab.reviving.set(true),
            Event::AutoReconnected => tab.reviving.set(false),
        }
        self.repaint();
    }

    fn on_retry_timer(&self) {
        let waiting: Vec<_> =
            self.tabs.borrow().iter().filter(|t| t.retry_at.get().is_some()).cloned().collect();
        if waiting.is_empty() {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_RETRY);
            }
        }
        for t in &waiting {
            if t.retry_at.get().is_some_and(|at| at <= Instant::now()) {
                t.tries.set(t.tries.get() + 1);
                log!("{}: automatic attempt {}", t.session().name, t.tries.get());
                self.connect(t, false);
            } else if self.is_active(t) {
                self.repaint(); // the countdown
            }
        }
    }

    // ---- resolution ----------------------------------------------------------------------

    fn schedule_resize(&self, delay: u32) {
        unsafe { SetTimer(Some(self.hwnd), TIMER_RESIZE, delay, None) };
    }

    fn on_resize_timer(&self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_RESIZE);
            if self.in_size_move.get() || IsIconic(self.hwnd).as_bool() {
                return;
            }
        }
        let Some(tab) = self.active_tab() else { return };
        let Some(view) = tab.view.borrow().clone() else { return };
        if !tab.connected() || tab.logged_in.get().is_none() {
            return;
        }
        // the input window may have been created only after the login completed
        self.focus_active();
        view.watch_keys();
        let rc = self.picture();
        let wanted = session_size(rc.right - rc.left, rc.bottom - rc.top);
        let step = tab.resizer.borrow_mut().step(wanted);
        match step {
            Step::Idle => {}
            Step::Send(size) => {
                let r = view.resize_session(size);
                log!("view {}: resize to {size:?}: {r:?}", tab.view_id.get());
                self.schedule_resize(RESIZE_RETRY_MS);
            }
            Step::GiveUp => {
                log!("view {}: no answer to resizing, scaling instead", tab.view_id.get());
                view.set_smart_sizing(true);
            }
        }
    }

    // ---- menus ---------------------------------------------------------------------------

    /// Returns the chosen command id, 0 for none.
    unsafe fn popup(&self, menu: HMENU, at: POINT) -> usize {
        unsafe {
            self.in_menu.set(true);
            let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY, at.x, at.y, None, self.hwnd, None);
            self.in_menu.set(false);
            let _ = DestroyMenu(menu);
            self.focus_active();
            cmd.0 as usize
        }
    }

    fn home_menu(&self) {
        let Some(s) = self.selected() else {
            let group = self.home.selected_group();
            let Ok(menu) = (unsafe { CreatePopupMenu() }) else { return };
            unsafe {
                let _ = AppendMenuW(menu, MF_STRING, home::NEW, w!("New session"));
                if self.popup(menu, self.home.menu_point()) == home::NEW {
                    self.add(Session { group: group.unwrap_or_default(), ..Default::default() });
                }
            }
            return;
        };
        let saved = matches!(secret::load(&s.account(&s.username)), Ok(Some(_)));
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let _ = AppendMenuW(menu, MF_STRING, home::OPEN, w!("Connect"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, MF_STRING, home::EDIT, w!("Edit"));
            let _ = AppendMenuW(menu, MF_STRING, home::COPY, w!("Duplicate"));
            let gray = if saved { MF_STRING } else { MF_STRING | MF_GRAYED };
            let _ = AppendMenuW(menu, gray, home::FORGET, w!("Forget saved password"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, MF_STRING, home::DELETE, w!("Delete"));
            let cmd = self.popup(menu, self.home.menu_point());
            if cmd != 0 {
                self.command(WPARAM(cmd | 1 << 16), LPARAM(0));
            }
        }
    }

    // ---- session list --------------------------------------------------------------------

    fn selected(&self) -> Option<Session> {
        self.home.selected().and_then(|i| self.sessions().get(i).cloned())
    }

    fn command(&self, wp: WPARAM, lp: LPARAM) {
        let (action, refill) = self.home.command(wp, lp);
        if refill {
            let key = self.selected().map(|s| s.key().to_string());
            return self.fill_home(key.as_deref());
        }
        let selected = self.selected();
        match (action, selected) {
            (home::ESCAPE, _) => self.home.clear_search(),
            (home::NEW, s) => {
                let group = s.map(|s| s.group).or(self.home.selected_group()).unwrap_or_default();
                self.add(Session { group, ..Default::default() });
            }
            (home::FILE, _) => {
                let arg = HSTRING::from(format!("\"{}\"", self.path.display()));
                unsafe {
                    ShellExecuteW(Some(self.hwnd), None, w!("notepad.exe"), &arg, None, SW_SHOWNORMAL);
                }
            }
            (home::MENU, _) => self.home_menu(),
            (home::ABOUT, _) => about::show(self.hwnd),
            (home::OPEN, Some(s)) => self.open(s),
            (home::EDIT, Some(s)) => self.edit(&s),
            (home::COPY, Some(s)) => {
                self.add(Session { id: String::new(), name: format!("{} copy", s.name), ..s });
            }
            (home::DELETE, Some(s)) => self.delete(&s),
            (home::FORGET, Some(s)) => {
                if let Err(e) = secret::forget(&s.account(&s.username)) {
                    self.error(&format!("Cannot forget the password: {e}"));
                }
            }
            _ => {}
        }
    }

    fn add(&self, template: Session) {
        self.show_editor("New session", &template, None);
    }

    fn edit(&self, s: &Session) {
        self.show_editor("Edit session", s, Some(s.key()));
    }

    /// `key` names the entry to change; without one a new entry is added.
    fn show_editor(&self, title: &str, start: &Session, key: Option<&str>) {
        let mut groups: Vec<String> = Vec::new();
        for s in self.sessions().iter() {
            if !s.group.trim().is_empty() && !groups.iter().any(|g| g == s.group.trim()) {
                groups.push(s.group.trim().to_string());
            }
        }
        let old_account = start.account(&start.username);
        let has_password = key.is_some() && matches!(secret::load(&old_account), Ok(Some(_)));
        let saved = RefCell::new(None);
        let save = |e: &editor::Edited| {
            let change = match key {
                Some(key) => Change::Update { key, session: &e.session },
                None => Change::Add(&e.session),
            };
            config::apply(&self.path, change)?;
            let stored = match &e.password {
                Some(p) => secret::store(&e.session.account(&e.session.username), p),
                None => Ok(()),
            };
            *saved.borrow_mut() = Some((e.session.clone(), stored));
            // open tabs use the new settings from their next connection on
            for t in self.tabs.borrow().iter().filter(|t| Some(t.session().key()) == key) {
                *t.session.borrow_mut() = Rc::new(e.session.clone());
                t.login.take();
                t.save_login.set(false);
            }
            Ok(())
        };
        editor::edit(self.hwnd, title, start, &groups, has_password, &save);
        let result = saved.take();
        if let Some((s, stored)) = result {
            if let Err(e) = stored {
                self.error(&format!("The session was saved, but the password was not: {e}"));
            }
            self.load(Some(s.key()));
            if key.is_some() {
                self.forget_unused(&old_account);
            }
            self.repaint();
        }
    }

    fn delete(&self, s: &Session) {
        let text = HSTRING::from(format!("Delete the session \"{}\" and its saved password?", s.name));
        let answer = unsafe {
            MessageBoxW(Some(self.hwnd), &text, w!("tabtsc"), MB_OKCANCEL | MB_ICONQUESTION | MB_DEFBUTTON2)
        };
        if answer != IDOK {
            return;
        }
        match config::apply(&self.path, Change::Remove { key: s.key() }) {
            Ok(()) => {
                self.load(None);
                self.forget_unused(&s.account(&s.username));
            }
            Err(e) => self.error(&format!("Cannot delete: {e}")),
        }
    }

    /// Removes a saved password that no session refers to any more.
    fn forget_unused(&self, account: &str) {
        if !self.sessions().iter().any(|s| s.account(&s.username) == account)
            && let Err(e) = secret::forget(account)
        {
            log!("saved password not removed: {e}");
        }
    }

    fn tab_menu(&self, tab: &Rc<Tab>) {
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let _ = AppendMenuW(menu, MF_STRING, 1, w!("Reconnect"));
            let _ = AppendMenuW(menu, MF_STRING, 2, w!("Reconnect with another password"));
            if tab.retry_at.get().is_some() {
                let _ = AppendMenuW(menu, MF_STRING, 4, w!("Stop reconnecting"));
            }
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let full = match self.full.get() {
                Some(_) => w!("Exit full screen\tCtrl+Alt+Enter"),
                None => w!("Full screen\tCtrl+Alt+Enter"),
            };
            let _ = AppendMenuW(menu, MF_STRING, 5, full);
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, MF_STRING, 3, w!("Close"));
            let mut at = POINT::default();
            let _ = GetCursorPos(&mut at);
            let cmd = self.popup(menu, at);
            if !self.is_open(tab) {
                return;
            }
            match cmd {
                1 => {
                    tab.tries.set(0);
                    self.connect(tab, true);
                }
                2 => {
                    *tab.ask.borrow_mut() = Some("Enter the new user name and password".into());
                    tab.tries.set(0);
                    self.connect(tab, true);
                }
                3 => self.close(tab),
                4 => {
                    tab.retry_at.set(None);
                    self.repaint();
                }
                5 => {
                    self.activate(Some(tab.clone()));
                    self.toggle_full_screen();
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_only_after_network_failures_and_not_forever() {
        assert_eq!(retry_delay(2308, 0, 0), Some(Duration::from_secs(3)));
        assert_eq!(retry_delay(516, 0, 40), Some(Duration::from_secs(30)));
        assert_eq!(retry_delay(516, 0, RETRY_LIMIT), None);
        assert_eq!(retry_delay(DISCONNECT_BAD_CREDENTIALS, 0, 1), None);
        assert_eq!(retry_delay(2308, 5, 0), None); // taken over by another client
    }
}
