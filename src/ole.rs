//! Late-bound property access plus the minimal OLE container an ActiveX control needs.

#![allow(non_snake_case)] // COM method names

use windows::{
    Win32::{
        Foundation::{DISP_E_MEMBERNOTFOUND, E_NOTIMPL, HWND, LPARAM, RECT, SIZE, VARIANT_BOOL, WPARAM},
        System::{
            Com::*,
            Ole::*,
            Variant::VARIANT,
        },
        UI::WindowsAndMessaging::{GetClientRect, HMENU, MSG, PostMessageW, WM_APP},
    },
    core::{BOOL, BSTR, GUID, HSTRING, IUnknown, IUnknown_Vtbl, Interface, OutRef, PCWSTR, Ref, Result, implement, interface},
};

/// Posted to the main window: `wparam` is the view id, `lparam` a boxed [`Event`].
pub const WM_RDP_EVENT: u32 = WM_APP + 1;

// ---- IDispatch helpers -------------------------------------------------------------------

fn invoke(obj: &IDispatch, name: &str, flags: DISPATCH_FLAGS, args: &mut [VARIANT]) -> Result<VARIANT> {
    unsafe {
        let wide = HSTRING::from(name);
        let mut id = 0;
        obj.GetIDsOfNames(&GUID::zeroed(), &PCWSTR(wide.as_ptr()), 1, 0, &mut id)?;
        args.reverse(); // IDispatch takes arguments last to first
        let mut put = DISPID_PROPERTYPUT;
        let is_put = flags == DISPATCH_PROPERTYPUT;
        let params = DISPPARAMS {
            rgvarg: args.as_mut_ptr(),
            rgdispidNamedArgs: if is_put { &mut put } else { std::ptr::null_mut() },
            cArgs: args.len() as u32,
            cNamedArgs: is_put as u32,
        };
        let mut out = VARIANT::default();
        obj.Invoke(id, &GUID::zeroed(), 0, flags, &params, Some(&mut out), None, None)?;
        Ok(out)
    }
}

pub fn get(obj: &IDispatch, name: &str) -> Result<VARIANT> {
    invoke(obj, name, DISPATCH_PROPERTYGET, &mut [])
}

pub fn get_obj(obj: &IDispatch, name: &str) -> Result<IDispatch> {
    IDispatch::try_from(&get(obj, name)?)
}

pub fn put(obj: &IDispatch, name: &str, value: impl Into<VARIANT>) -> Result<()> {
    invoke(obj, name, DISPATCH_PROPERTYPUT, &mut [value.into()]).map(drop)
}

pub fn call(obj: &IDispatch, name: &str, args: &mut [VARIANT]) -> Result<VARIANT> {
    invoke(obj, name, DISPATCH_METHOD, args)
}

// ---- mstscax interfaces that are not in the Windows metadata -------------------------------

#[interface("302d8188-0052-4807-806a-362b628f9ac5")]
pub unsafe trait IMsRdpExtendedSettings: IUnknown {
    pub unsafe fn put_Property(&self, name: *mut std::ffi::c_void, value: *const VARIANT) -> windows::core::HRESULT;
    pub unsafe fn get_Property(&self, name: *mut std::ffi::c_void, value: *mut VARIANT) -> windows::core::HRESULT;
}

pub fn put_extended(ctl: &impl Interface, name: &str, value: u32) -> Result<()> {
    let name = BSTR::from(name);
    let value = VARIANT::from(value);
    unsafe {
        let ext: IMsRdpExtendedSettings = ctl.cast()?;
        ext.put_Property(name.as_ptr() as *mut _, &value).ok()
    }
}

/// `IMsRdpClientNonScriptable5::put_AllowPromptingForCredentials(false)`. With it on, the control
/// asks by itself after a wrong password, and we could not tell which password finally worked.
pub fn disallow_prompting(ctl: &impl Interface) -> Result<()> {
    const IID: GUID = GUID::from_u128(0x4f6996d5_d7b1_412c_b0ff_063718566907);
    // the 61st and 62nd method after IUnknown's three; order taken from the type library
    const PUT: usize = 3 + 60;
    const GET: usize = 3 + 61;
    type Put = unsafe extern "system" fn(*mut std::ffi::c_void, VARIANT_BOOL) -> windows::core::HRESULT;
    type Get = unsafe extern "system" fn(*mut std::ffi::c_void, *mut VARIANT_BOOL) -> windows::core::HRESULT;
    unsafe {
        let mut raw = std::ptr::null_mut();
        ctl.query(&IID, &mut raw).ok()?;
        let _release = windows::core::IUnknown::from_raw(raw);
        let vtable = *(raw as *const *const usize);
        let put: Put = std::mem::transmute(*vtable.add(PUT));
        let get: Get = std::mem::transmute(*vtable.add(GET));
        put(raw, VARIANT_BOOL(0)).ok()?;
        let mut now = VARIANT_BOOL(-1);
        get(raw, &mut now).ok()?;
        if now.as_bool() { Err(windows::Win32::Foundation::E_UNEXPECTED.into()) } else { Ok(()) }
    }
}

/// Calls method number `N` of a COM interface that is missing from the metadata.
unsafe fn method<F: Copy>(raw: *mut std::ffi::c_void, number: usize) -> F {
    const { assert!(size_of::<F>() == size_of::<usize>()) };
    unsafe { std::mem::transmute_copy(&*(*(raw as *const *const usize)).add(number)) }
}

/// Shares the drives that `wanted` picks, and those connected later if `later`.
/// The numbers of the methods are taken from the type library.
pub fn select_drives(ctl: &impl Interface, wanted: impl Fn(char) -> bool, later: bool) -> Result<()> {
    use std::ffi::c_void;
    use windows::core::HRESULT;
    const CLIENT: GUID = GUID::from_u128(0xb3378d90_0728_45c7_8ed7_b6159fb92219); // IMsRdpClientNonScriptable3
    type PutBool = unsafe extern "system" fn(*mut c_void, VARIANT_BOOL) -> HRESULT;
    type GetBool = unsafe extern "system" fn(*mut c_void, *mut VARIANT_BOOL) -> HRESULT;
    type GetObj = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT;
    type GetAt = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> HRESULT;
    type GetCount = unsafe extern "system" fn(*mut c_void, *mut u32) -> HRESULT;
    type GetName = unsafe extern "system" fn(*mut c_void, *mut BSTR) -> HRESULT;
    unsafe {
        let mut client = std::ptr::null_mut();
        ctl.query(&CLIENT, &mut client).ok()?;
        let _client = IUnknown::from_raw(client);
        method::<PutBool>(client, 25)(client, later.into()).ok()?; // RedirectDynamicDrives
        let mut list = std::ptr::null_mut();
        method::<GetObj>(client, 30)(client, &mut list).ok()?; // DriveCollection
        let _list = IUnknown::from_raw(list);
        method::<PutBool>(list, 3)(list, false.into()).ok()?; // RescanDrives
        let mut count = 0;
        method::<GetCount>(list, 5)(list, &mut count).ok()?;
        for i in 0..count {
            let mut drive = std::ptr::null_mut();
            method::<GetAt>(list, 4)(list, i, &mut drive).ok()?;
            let _drive = IUnknown::from_raw(drive);
            let mut name = BSTR::new();
            method::<GetName>(drive, 3)(drive, &mut name).ok()?;
            let on = name.to_string().chars().next().is_some_and(&wanted);
            method::<PutBool>(drive, 4)(drive, on.into()).ok()?; // RedirectionState
            let mut now = VARIANT_BOOL::default();
            method::<GetBool>(drive, 5)(drive, &mut now).ok()?;
            if now.as_bool() != on {
                return Err(windows::Win32::Foundation::E_UNEXPECTED.into());
            }
        }
        Ok(())
    }
}

/// The control's event dispinterface; it asks the sink for exactly this IID.
#[interface("336d5562-efa8-482e-8cb3-c5c0fc7a7db6")]
pub unsafe trait IMsTscAxEvents: IDispatch {}

// ---- events ------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
#[allow(dead_code)] // some payloads are only read by the log
pub enum Event {
    Connected,
    LoginComplete,
    Disconnected(i32),
    FatalError(i32),
    LogonError(i32),
    SizeChanged(u32, u32),
    AutoReconnecting(i32),
    AutoReconnected,
}

/// Forwards control events as posted messages, so none is handled inside a control callback.
/// Destroying the control from its own OnDisconnected would be fatal.
#[implement(IMsTscAxEvents)]
pub struct Sink {
    pub main: HWND,
    pub view: usize,
}

impl IMsTscAxEvents_Impl for Sink_Impl {}

impl IDispatch_Impl for Sink_Impl {
    fn GetTypeInfoCount(&self) -> Result<u32> {
        Ok(0)
    }
    fn GetTypeInfo(&self, _: u32, _: u32) -> Result<ITypeInfo> {
        Err(E_NOTIMPL.into())
    }
    fn GetIDsOfNames(&self, _: *const GUID, _: *const PCWSTR, _: u32, _: u32, _: *mut i32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Invoke(
        &self,
        id: i32,
        _: *const GUID,
        _: u32,
        _: DISPATCH_FLAGS,
        params: *const DISPPARAMS,
        _: *mut VARIANT,
        _: *mut EXCEPINFO,
        _: *mut u32,
    ) -> Result<()> {
        // argument `i` in declaration order
        let int = |i: u32| unsafe {
            params
                .as_ref()
                .filter(|p| i < p.cArgs)
                .and_then(|p| i32::try_from(&*p.rgvarg.add((p.cArgs - 1 - i) as usize)).ok())
                .unwrap_or(0)
        };
        let event = match id {
            2 => Event::Connected,
            3 => Event::LoginComplete,
            4 => Event::Disconnected(int(0)),
            10 => Event::FatalError(int(0)),
            12 => Event::SizeChanged(int(0) as u32, int(1) as u32),
            17 => Event::AutoReconnecting(int(0)),
            22 => Event::LogonError(int(0)),
            33 => Event::AutoReconnected,
            // unhandled events keep the control's default for their by-ref results
            1..=35 => return Ok(()),
            _ => return Err(DISP_E_MEMBERNOTFOUND.into()),
        };
        let boxed = Box::into_raw(Box::new(event));
        unsafe {
            if PostMessageW(Some(self.main), WM_RDP_EVENT, WPARAM(self.view), LPARAM(boxed as isize)).is_err() {
                drop(Box::from_raw(boxed));
            }
        }
        Ok(())
    }
}

// ---- container ---------------------------------------------------------------------------

const INPLACE_E_NOTOOLSPACE: windows::core::HRESULT = windows::core::HRESULT(0x800401A1_u32 as i32);

/// The site of one control, filling the client area of `holder`.
#[implement(IOleClientSite, IOleInPlaceSite, IOleInPlaceFrame)]
pub struct Site {
    pub holder: HWND,
}

fn client_rect(hwnd: HWND) -> RECT {
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
    }
    rc
}

impl IOleClientSite_Impl for Site_Impl {
    fn SaveObject(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetMoniker(&self, _: &OLEGETMONIKER, _: &OLEWHICHMK) -> Result<IMoniker> {
        Err(E_NOTIMPL.into())
    }
    fn GetContainer(&self) -> Result<IOleContainer> {
        Err(windows::Win32::Foundation::E_NOINTERFACE.into())
    }
    fn ShowObject(&self) -> Result<()> {
        Ok(())
    }
    fn OnShowWindow(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
    fn RequestNewObjectLayout(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

impl IOleWindow_Impl for Site_Impl {
    fn GetWindow(&self) -> Result<HWND> {
        Ok(self.holder)
    }
    fn ContextSensitiveHelp(&self, _: BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

impl IOleInPlaceSite_Impl for Site_Impl {
    fn CanInPlaceActivate(&self) -> Result<()> {
        Ok(())
    }
    fn OnInPlaceActivate(&self) -> Result<()> {
        Ok(())
    }
    fn OnUIActivate(&self) -> Result<()> {
        Ok(())
    }
    fn GetWindowContext(
        &self,
        frame: OutRef<IOleInPlaceFrame>,
        doc: OutRef<IOleInPlaceUIWindow>,
        pos: *mut RECT,
        clip: *mut RECT,
        info: *mut OLEINPLACEFRAMEINFO,
    ) -> Result<()> {
        use windows::core::ComObjectInterface;
        let me: windows::core::InterfaceRef<IOleInPlaceFrame> = self.as_interface_ref();
        frame.write(Some(me.to_owned()))?;
        doc.write(None)?;
        let rc = client_rect(self.holder);
        unsafe {
            *pos = rc;
            *clip = rc;
            (*info).fMDIApp = BOOL(0);
            (*info).hwndFrame = self.holder;
            (*info).haccel = Default::default();
            (*info).cAccelEntries = 0;
        }
        Ok(())
    }
    fn Scroll(&self, _: &SIZE) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn OnUIDeactivate(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
    fn OnInPlaceDeactivate(&self) -> Result<()> {
        Ok(())
    }
    fn DiscardUndoState(&self) -> Result<()> {
        Ok(())
    }
    fn DeactivateAndUndo(&self) -> Result<()> {
        Ok(())
    }
    fn OnPosRectChange(&self, _: *const RECT) -> Result<()> {
        Ok(()) // the holder dictates the size
    }
}

impl IOleInPlaceUIWindow_Impl for Site_Impl {
    fn GetBorder(&self) -> Result<RECT> {
        Err(INPLACE_E_NOTOOLSPACE.into())
    }
    fn RequestBorderSpace(&self, _: *const RECT) -> Result<()> {
        Err(INPLACE_E_NOTOOLSPACE.into())
    }
    fn SetBorderSpace(&self, _: *const RECT) -> Result<()> {
        Ok(())
    }
    fn SetActiveObject(&self, _: Ref<IOleInPlaceActiveObject>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
}

impl IOleInPlaceFrame_Impl for Site_Impl {
    fn InsertMenus(&self, _: HMENU, _: *mut OLEMENUGROUPWIDTHS) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SetMenu(&self, _: HMENU, _: isize, _: HWND) -> Result<()> {
        Ok(())
    }
    fn RemoveMenus(&self, _: HMENU) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SetStatusText(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn EnableModeless(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
    fn TranslateAccelerator(&self, _: *const MSG, _: u16) -> Result<()> {
        Err(windows::Win32::Foundation::S_FALSE.into())
    }
}
