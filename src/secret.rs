//! Saved passwords in the Windows Credential Manager, and the system credential prompt.

use windows::{
    Win32::{
        Foundation::{ERROR_CANCELLED, ERROR_NOT_FOUND, HWND},
        Graphics::Gdi::HBITMAP,
        Security::Credentials::*,
        System::Com::CoTaskMemFree,
    },
    core::{BOOL, HSTRING, PCWSTR, PWSTR},
};

/// Saves under `account` for the current Windows user on this PC.
pub fn store(account: &str, password: &str) -> windows::core::Result<()> {
    let target = HSTRING::from(account);
    let mut secret: Vec<u8> = password.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let c = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(target.as_ptr().cast_mut()),
        // only shown in the Credential Manager
        UserName: PWSTR(target.as_ptr().cast_mut()),
        CredentialBlobSize: secret.len() as u32,
        CredentialBlob: secret.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    let r = unsafe { CredWriteW(&c, 0) };
    secret.fill(0);
    r
}

pub fn load(account: &str) -> windows::core::Result<Option<String>> {
    unsafe {
        let mut c = std::ptr::null_mut();
        match CredReadW(&HSTRING::from(account), CRED_TYPE_GENERIC, None, &mut c) {
            Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => return Ok(None),
            r => r?,
        }
        let (data, len) = ((*c).CredentialBlob, (*c).CredentialBlobSize as usize);
        let bytes = if len == 0 { &[] } else { std::slice::from_raw_parts(data, len) };
        let text: Vec<u16> = bytes.as_chunks().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
        CredFree(c.cast());
        Ok(Some(String::from_utf16_lossy(&text)))
    }
}

/// Removing one that does not exist is fine.
pub fn forget(account: &str) -> windows::core::Result<()> {
    match unsafe { CredDeleteW(&HSTRING::from(account), CRED_TYPE_GENERIC, None) } {
        Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => Ok(()),
        r => r,
    }
}

pub struct Credentials {
    pub user: String,
    pub password: String,
    pub save: bool,
}

/// Shows the Windows credential dialog. `None` when cancelled.
pub fn prompt(
    owner: HWND,
    target: &str,
    user: &str,
    note: &str,
) -> windows::core::Result<Option<Credentials>> {
    unsafe {
        let title = HSTRING::from(format!("Connect to {target}"));
        let note = HSTRING::from(note);
        let info = CREDUI_INFOW {
            cbSize: size_of::<CREDUI_INFOW>() as u32,
            hwndParent: owner,
            pszMessageText: PCWSTR(note.as_ptr()),
            pszCaptionText: PCWSTR(title.as_ptr()),
            hbmBanner: HBITMAP::default(),
        };

        // prefill the user name
        let mut packed = vec![0u8; 2048];
        let mut packed_len = packed.len() as u32;
        let (u, empty) = (HSTRING::from(user), HSTRING::new());
        let prefill = !user.is_empty()
            && CredPackAuthenticationBufferW(
                CRED_PACK_GENERIC_CREDENTIALS,
                PCWSTR(u.as_ptr()),
                PCWSTR(empty.as_ptr()),
                Some(packed.as_mut_ptr()),
                &mut packed_len,
            )
            .is_ok();

        let mut package = 0u32;
        let mut out = std::ptr::null_mut();
        let mut out_len = 0u32;
        let mut save = BOOL(0);
        let rc = CredUIPromptForWindowsCredentialsW(
            Some(&info),
            0,
            &mut package,
            prefill.then_some(packed.as_ptr().cast()),
            if prefill { packed_len } else { 0 },
            &mut out,
            &mut out_len,
            Some(&mut save),
            CREDUIWIN_GENERIC | CREDUIWIN_CHECKBOX,
        );
        if rc == ERROR_CANCELLED.0 {
            return Ok(None);
        }
        windows::Win32::Foundation::WIN32_ERROR(rc).ok()?;

        let (mut ub, mut pb) = ([0u16; 514], [0u16; 514]);
        let (mut ul, mut pl) = (ub.len() as u32, pb.len() as u32);
        let r = CredUnPackAuthenticationBufferW(
            CRED_PACK_FLAGS(0),
            out,
            out_len,
            Some(PWSTR(ub.as_mut_ptr())),
            &mut ul,
            None,
            None,
            Some(PWSTR(pb.as_mut_ptr())),
            &mut pl,
        );
        std::ptr::write_bytes(out.cast::<u8>(), 0, out_len as usize);
        CoTaskMemFree(Some(out));
        r?;
        let text = |b: &[u16]| {
            String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())])
        };
        let c = Credentials { user: text(&ub), password: text(&pb), save: save.as_bool() };
        pb.fill(0);
        Ok(Some(c))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_round_trip() {
        let account = format!("tabtsc:test-{}@localhost:0", std::process::id());
        assert_eq!(load(&account).unwrap(), None);
        for p in ["p@ss 密码", ""] {
            store(&account, p).unwrap();
            assert_eq!(load(&account).unwrap().as_deref(), Some(p));
        }
        forget(&account).unwrap();
        forget(&account).unwrap();
        assert_eq!(load(&account).unwrap(), None);
    }
}
