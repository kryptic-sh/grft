//! Who owns a file on Windows, as Git for Windows 2.56.1 decides (its
//! rules as `compat/mingw.c` behaves, read for behaviour): the user's own
//! files, files owned by the Administrators group when the user is an
//! administrator (elevated or not), and `HOME` itself whoever owns it.
//! Compiled and run only by CI's Windows jobs; nothing here has been run
//! on Windows from the machine it was written on.

use std::ffi::c_void;
use std::fmt::Write;
use std::ptr;

use windows_sys::Win32::Foundation::{
    CloseHandle,
    ERROR_SUCCESS,
    HANDLE,
    LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW,
    GetNamedSecurityInfoW,
    SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    CheckTokenMembership,
    DACL_SECURITY_INFORMATION,
    EqualSid,
    GetTokenInformation,
    IsValidSid,
    IsWellKnownSid,
    LookupAccountSidW,
    OWNER_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR,
    PSID,
    SID_NAME_USE,
    TOKEN_ELEVATION_TYPE,
    TOKEN_LINKED_TOKEN,
    TOKEN_QUERY,
    TOKEN_USER,
    TokenElevationType,
    TokenElevationTypeLimited,
    TokenLinkedToken,
    TokenUser,
    WinBuiltinAdministratorsSid,
    WinWorldSid,
};
use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW;
use windows_sys::Win32::System::SystemServices::FILE_PERSISTENT_ACLS;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess,
    OpenProcessToken,
};

use super::OwnerContext;
use crate::path;

/// A SID of ours as the APIs take it; they only read through it.
fn as_psid(sid: &[u32]) -> PSID {
    sid.as_ptr().cast_mut().cast()
}

/// `s` as a NUL-terminated wide string; `None` when it holds a NUL or is
/// not UTF-8 (no path Windows can name).
fn wide(s: &[u8]) -> Option<Vec<u16>> {
    let s = std::str::from_utf8(s).ok()?;
    if s.contains('\0') {
        return None;
    }
    Some(s.encode_utf16().chain([0]).collect())
}

/// A handle closed when dropped.
struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the handle was opened by this process and is closed
            // once, here.
            unsafe { CloseHandle(self.0) };
        }
    }
}

/// Memory Windows allocated with `LocalAlloc`, freed when dropped.
struct Local(*mut c_void);

impl Drop for Local {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the pointer came from an API that says to free it
            // with LocalFree, and is freed once, here.
            unsafe { LocalFree(self.0) };
        }
    }
}

/// The current process's token, and, for an administrator not running
/// elevated, the elevated token linked to it.
struct Tokens {
    user_sid: Vec<u32>,
    _token: Handle,
    linked: Option<Handle>,
}

fn tokens() -> Option<Tokens> {
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: GetCurrentProcess returns a pseudo-handle that needs no
    // closing; `token` is a writable handle of ours.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) } == 0 {
        return None;
    }
    let token = Handle(token);
    let mut len = 0u32;
    // SAFETY: asking for the size only: a null buffer of length 0, and
    // `len` writable.
    unsafe { GetTokenInformation(token.0, TokenUser, ptr::null_mut(), 0, &raw mut len) };
    // u64 words, so the TOKEN_USER at the start is aligned.
    let mut buf = vec![0u64; (len as usize).div_ceil(8)];
    let size = u32::try_from(buf.len() * 8).ok()?;
    // SAFETY: `buf` is writable for `size` bytes and aligned for
    // TOKEN_USER; `len` writable.
    if unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            buf.as_mut_ptr().cast(),
            size,
            &raw mut len,
        )
    } == 0
    {
        return None;
    }
    // SAFETY: on success the buffer starts with a TOKEN_USER whose SID
    // points into the buffer, which is alive.
    let sid = unsafe { (*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    let user_sid = sid_bytes(sid)?;
    let mut elevation: TOKEN_ELEVATION_TYPE = 0;
    let mut got = 0u32;
    // SAFETY: `elevation` is writable for its size; `got` writable.
    let ok = unsafe {
        GetTokenInformation(
            token.0,
            TokenElevationType,
            (&raw mut elevation).cast(),
            size_of::<TOKEN_ELEVATION_TYPE>() as u32,
            &raw mut got,
        )
    };
    let mut linked = None;
    if ok != 0 && elevation == TokenElevationTypeLimited {
        let mut link = TOKEN_LINKED_TOKEN {
            LinkedToken: ptr::null_mut(),
        };
        // SAFETY: `link` is writable for its size; `got` writable.
        let ok = unsafe {
            GetTokenInformation(
                token.0,
                TokenLinkedToken,
                (&raw mut link).cast(),
                size_of::<TOKEN_LINKED_TOKEN>() as u32,
                &raw mut got,
            )
        };
        if ok != 0 {
            linked = Some(Handle(link.LinkedToken));
        }
    }
    Some(Tokens {
        user_sid,
        _token: token,
        linked,
    })
}

/// A copy of the SID at `sid`, so it outlives the memory it is in, in
/// 32-bit words, as a SID is aligned.
fn sid_bytes(sid: PSID) -> Option<Vec<u32>> {
    // SAFETY: IsValidSid only reads a SID through a pointer the caller got
    // from Windows.
    if sid.is_null() || unsafe { IsValidSid(sid) } == 0 {
        return None;
    }
    // SAFETY: checked valid just now, and Windows' own memory.
    Some(unsafe { super::copy_sid(sid.cast::<u8>()) })
}

pub(super) fn owns(
    file: &[u8],
    cx: &OwnerContext,
    report: &mut String,
    errors: &mut Vec<String>,
) -> bool {
    // Git for Windows takes no path it cannot hold in MAX_PATH.
    let Some(wpath) = wide(file).filter(|w| w.len() <= super::MAX_PATH) else {
        return false;
    };
    // HOME is the user's for all practical purposes, though an
    // administrator owns it.
    if cx
        .home
        .as_ref()
        .is_some_and(|home| super::is_home(&wpath[..wpath.len() - 1], home))
    {
        return true;
    }
    let mut owner: PSID = ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
    // SAFETY: `wpath` is NUL-terminated and alive; `owner` and
    // `descriptor` are writable, the other outputs are not asked for.
    let err = unsafe {
        GetNamedSecurityInfoW(
            wpath.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &raw mut owner,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &raw mut descriptor,
        )
    };
    // `owner` points into the descriptor, freed last.
    let _descriptor = Local(descriptor);
    if err != ERROR_SUCCESS {
        errors.push(format!(
            "failed to get owner for '{}' ({err})",
            path::display(file)
        ));
        return false;
    }
    let Some(owner_sid) = sid_bytes(owner) else {
        return false;
    };
    let tokens = tokens();
    let user = tokens.as_ref().map(|t| t.user_sid.clone());
    if let Some(user) = &user {
        // SAFETY: both are valid SIDs of ours, only read.
        if unsafe { EqualSid(as_psid(&owner_sid), as_psid(user)) } != 0 {
            return true;
        }
    }
    // SAFETY: a valid SID of ours, only read.
    let administrators =
        unsafe { IsWellKnownSid(as_psid(&owner_sid), WinBuiltinAdministratorsSid) } != 0;
    if administrators {
        let member = |token: HANDLE| {
            let mut is = 0;
            // SAFETY: a null token means the thread's or process's own;
            // the SID is valid and only read; `is` writable.
            let ok = unsafe { CheckTokenMembership(token, as_psid(&owner_sid), &raw mut is) };
            ok != 0 && is != 0
        };
        let linked = tokens.as_ref().and_then(|t| t.linked.as_ref());
        if member(ptr::null_mut()) || linked.is_some_and(|l| member(l.0)) {
            return true;
        }
    }
    // SAFETY: a valid SID of ours, only read.
    let everyone = unsafe { IsWellKnownSid(as_psid(&owner_sid), WinWorldSid) } != 0;
    let shown = path::display(file);
    if everyone && !acls_supported(file) {
        let _ = writeln!(
            report,
            "'{shown}' is on a file system that does not record ownership"
        );
    } else {
        let (user_name, user_sid) = match &user {
            Some(user) => (account(user), sid_string(user)),
            None => ("(none)".into(), "(none)".into()),
        };
        let _ = writeln!(
            report,
            "'{shown}' is owned by:\n\t{} ({})\nbut the current user is:\n\t{user_name} ({user_sid})",
            account(&owner_sid),
            sid_string(&owner_sid),
        );
    }
    false
}

/// Whether the volume `file` is on records ownership (FAT does not).
fn acls_supported(file: &[u8]) -> bool {
    let root = path::root_len(file);
    // The API documents a root with backslashes and a trailing one.
    let mut volume: Vec<u8> = file[..root]
        .iter()
        .map(|&b| if b == b'/' { b'\\' } else { b })
        .collect();
    if !volume.ends_with(b"\\") {
        volume.push(b'\\');
    }
    let Some(wroot) = (root > 0).then(|| wide(&volume)).flatten() else {
        return false;
    };
    let mut flags = 0u32;
    // SAFETY: `wroot` is NUL-terminated and alive; only the flags are
    // asked for, into a writable u32.
    let ok = unsafe {
        GetVolumeInformationW(
            wroot.as_ptr(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            &raw mut flags,
            ptr::null_mut(),
            0,
        )
    };
    ok != 0 && flags & FILE_PERSISTENT_ACLS != 0
}

/// `domain/user` for a SID, as Git for Windows names one.
fn account(sid: &[u32]) -> String {
    let (mut name_len, mut domain_len) = (0u32, 0u32);
    let mut kind: SID_NAME_USE = 0;
    // SAFETY: asking for the sizes only: null buffers, writable lengths.
    unsafe {
        LookupAccountSidW(
            ptr::null(),
            as_psid(sid),
            ptr::null_mut(),
            &raw mut name_len,
            ptr::null_mut(),
            &raw mut domain_len,
            &raw mut kind,
        )
    };
    let mut name = vec![0u16; name_len as usize];
    let mut domain = vec![0u16; domain_len as usize];
    // SAFETY: each buffer is writable for the length passed with it.
    let ok = unsafe {
        LookupAccountSidW(
            ptr::null(),
            as_psid(sid),
            name.as_mut_ptr(),
            &raw mut name_len,
            domain.as_mut_ptr(),
            &raw mut domain_len,
            &raw mut kind,
        )
    };
    if ok == 0 {
        return "(inconvertible)".into();
    }
    let text = |w: &[u16], len: u32| String::from_utf16_lossy(&w[..(len as usize).min(w.len())]);
    format!("{}/{}", text(&domain, domain_len), text(&name, name_len))
}

/// A SID as `S-1-5-...`.
fn sid_string(sid: &[u32]) -> String {
    let mut out: *mut u16 = ptr::null_mut();
    // SAFETY: the SID is valid and only read; `out` is writable, and what
    // Windows puts there is freed with LocalFree.
    if unsafe { ConvertSidToStringSidW(as_psid(sid), &raw mut out) } == 0 {
        return "(inconvertible)".into();
    }
    let _free = Local(out.cast());
    // SAFETY: on success `out` is a NUL-terminated wide string.
    let len = (0..).take_while(|&i| unsafe { *out.add(i) } != 0).count();
    // SAFETY: `len` wide characters were just read from it.
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(out, len) })
}
