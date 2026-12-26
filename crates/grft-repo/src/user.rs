//! The current user, where the standard library has no answer: whether it
//! owns a file (git's ownership check), may execute or enter one (git's
//! `access(X_OK)`), and another user's home directory (`~user`).
//!
//! On Unix through `libc`, on Windows through `windows-sys`; each `unsafe`
//! block is one call, with why it is sound beside it.

use std::path::Path;

/// What the ownership check needs from the environment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnerContext {
    /// `SUDO_UID`, which git trusts when it runs as root (Unix).
    pub sudo_uid: Option<Vec<u8>>,
    /// `HOME`, which Git for Windows counts as the user's own whoever owns
    /// it (Windows).
    pub home: Option<Vec<u8>>,
}

/// Whether the user owns `path` (not followed if it is a link), as git
/// 2.56.1 decides; a path that cannot be looked at is not owned. On
/// Windows, `report` gets the lines Git for Windows adds to its refusal
/// saying who owns it, and `errors` the `error:` lines it prints when it
/// cannot find out.
pub(crate) fn owns(
    path: &[u8],
    cx: &OwnerContext,
    report: &mut String,
    errors: &mut Vec<String>,
) -> bool {
    #[cfg(unix)]
    {
        let _ = (report, errors);
        unix::owns(path, cx)
    }
    #[cfg(windows)]
    {
        windows::owns(path, cx, report, errors)
    }
    #[cfg(not(any(unix, windows)))]
    compile_error!("grft-repo checks ownership on Unix and Windows only");
}

/// Whether the user whose effective ID is `euid` owns a file whose owner
/// is `owner`, as git decides on Unix: its owner is the user, or the user
/// is root and the owner is root or the user `SUDO_UID` names (`sudo_uid`,
/// read as [`parse_sudo_uid`] reads it).
pub fn uid_owns(owner: u32, euid: u32, sudo_uid: Option<&[u8]>) -> bool {
    const ROOT: u32 = 0;
    let mut trusted = euid;
    if euid == ROOT {
        if owner == ROOT {
            return true;
        }
        if let Some(id) = sudo_uid.and_then(parse_sudo_uid) {
            trusted = id;
        }
    }
    owner == trusted
}

/// `SUDO_UID` as git reads it: C's `strtoul` in base 10 (leading
/// whitespace and a sign allowed, a `-` counting down from the largest
/// number), the whole value a number that fits, then cut to a user ID's 32
/// bits as git assigns it to one. `None`, and so ignored, when empty or
/// anything else.
pub fn parse_sudo_uid(value: &[u8]) -> Option<u32> {
    let start = value
        .iter()
        .take_while(|&&b| matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r'))
        .count();
    let (negative, digits) = match &value[start..] {
        [b'-', rest @ ..] => (true, rest),
        [b'+', rest @ ..] => (false, rest),
        rest => (false, rest),
    };
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let n = digits.iter().try_fold(0u64, |n, &d| {
        n.checked_mul(10)?.checked_add(u64::from(d - b'0'))
    })?;
    let n = if negative { n.wrapping_neg() } else { n };
    // uid_t is 32 bits where git runs as root with sudo; the assignment
    // keeps the low bits.
    #[allow(clippy::cast_possible_truncation)]
    Some(n as u32)
}

/// Whether this process may execute `os` (for a directory, enter it), as
/// git asks with `access(X_OK)`: on Unix the kernel's answer for the real
/// user and group, as `access` gives it; Windows has no execute
/// permission, and Git for Windows asks only that `os` exists, which the
/// caller has seen.
pub(crate) fn may_execute(os: &Path) -> bool {
    #[cfg(unix)]
    {
        unix::may_execute(os)
    }
    #[cfg(windows)]
    {
        let _ = os;
        true
    }
    #[cfg(not(any(unix, windows)))]
    compile_error!("grft-repo checks permissions on Unix and Windows only");
}

/// The home directory of the user named `user`, for `~user`; `None` when
/// there is no such user. On Windows there is no lookup by name, and
/// `~user` is refused as git refuses an unknown user (not verified against
/// Git for Windows).
pub(crate) fn home_of(user: &[u8]) -> Option<Vec<u8>> {
    #[cfg(unix)]
    {
        unix::home_of(user)
    }
    #[cfg(windows)]
    {
        let _ = user;
        None
    }
    #[cfg(not(any(unix, windows)))]
    compile_error!("grft-repo looks up users on Unix and Windows only");
}

#[cfg(unix)]
mod unix {
    use std::ffi::{
        CStr,
        CString,
    };
    use std::fs;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;

    use super::OwnerContext;
    use crate::path;

    pub(super) fn owns(file: &[u8], cx: &OwnerContext) -> bool {
        let Ok(os) = path::to_os(file) else {
            return false;
        };
        let Ok(meta) = fs::symlink_metadata(os) else {
            return false;
        };
        super::uid_owns(meta.uid(), euid(), cx.sudo_uid.as_deref())
    }

    /// The process's effective user ID.
    fn euid() -> u32 {
        // SAFETY: geteuid takes nothing, cannot fail and touches no memory
        // of ours (POSIX: "shall always be successful").
        unsafe { libc::geteuid() }
    }

    pub(super) fn may_execute(os: &Path) -> bool {
        // A path holding a NUL names no file.
        let Ok(c_path) = CString::new(os.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: `c_path` is a NUL-terminated string that outlives the
        // call, and access only reads it.
        unsafe { libc::access(c_path.as_ptr(), libc::X_OK) == 0 }
    }

    /// The most buffer grft gives `getpwnam_r` for one entry: far more
    /// than any real one needs, so a lookup that keeps asking for more
    /// stops.
    const PASSWD_BUFFER_MAX: usize = 1 << 20;

    /// The buffer a lookup starts with, doubled while it is too small.
    const PASSWD_BUFFER_START: usize = 1024;

    pub(super) fn home_of(user: &[u8]) -> Option<Vec<u8>> {
        let name = CString::new(user).ok()?;
        // SAFETY: the call is getpwnam_r itself, with the arguments it is
        // handed, which `lookup_home` makes valid.
        unsafe {
            lookup_home(&name, |name, entry, buf, len, found| {
                libc::getpwnam_r(name, entry, buf, len, found)
            })
        }
    }

    /// The home directory of the user `name`, looked up with `call`, a
    /// call as `getpwnam_r` makes: given a buffer of its own, starting at
    /// [`PASSWD_BUFFER_START`] and doubled while the call says `ERANGE`, up to
    /// [`PASSWD_BUFFER_MAX`]. Apart from the real call, so the buffer
    /// handling can be run under Miri with a stand-in.
    ///
    /// # Safety
    ///
    /// `call` must do what `getpwnam_r` does with its arguments: write
    /// only within `entry`, `found` and the `len` bytes at `buf`, and on
    /// returning 0 with a non-null `found` leave `entry.pw_dir` null or
    /// pointing at a NUL-terminated string within `buf`.
    pub(super) unsafe fn lookup_home(
        name: &CStr,
        call: impl FnMut(
            *const libc::c_char,
            *mut libc::passwd,
            *mut libc::c_char,
            usize,
            *mut *mut libc::passwd,
        ) -> libc::c_int,
    ) -> Option<Vec<u8>> {
        let mut call = call;
        let mut size = PASSWD_BUFFER_START;
        loop {
            let mut buf = vec![0u8; size];
            // SAFETY: an all-zero passwd is a valid value of the C struct
            // (integers and null pointers), which the call overwrites.
            let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
            let mut found: *mut libc::passwd = std::ptr::null_mut();
            // Every pointer is to memory of ours that outlives the call:
            // `name` NUL-terminated, `entry` and `found` writable, and
            // `buf` writable for exactly the length given.
            let rc = call(
                name.as_ptr(),
                &raw mut entry,
                buf.as_mut_ptr().cast(),
                buf.len(),
                &raw mut found,
            );
            if rc == libc::ERANGE && size < PASSWD_BUFFER_MAX {
                size *= 2;
                continue;
            }
            if rc != 0 || found.is_null() || entry.pw_dir.is_null() {
                return None;
            }
            // SAFETY: by the caller's promise `pw_dir` points to a
            // NUL-terminated string in `buf`, which is still alive and not
            // written to.
            let dir = unsafe { CStr::from_ptr(entry.pw_dir) };
            return Some(dir.to_bytes().to_vec());
        }
    }
}

/// Windows' `MAX_PATH`: the most UTF-16 units, the NUL included, Git for
/// Windows holds a path or `HOME` in for its ownership check.
#[cfg(any(windows, test))]
pub(crate) const MAX_PATH: usize = 260;

/// Whether `path` (UTF-16, no NUL) is `home`, the `HOME` variable, as Git
/// for Windows compares them: the strings as they are, ASCII letters in
/// any case, separators not made alike; and never when `HOME` does not fit
/// in `MAX_PATH`, where it gives up on it.
#[cfg(any(windows, test))]
pub(crate) fn is_home(path: &[u16], home: &[u8]) -> bool {
    let home: Vec<u16> = String::from_utf8_lossy(home).encode_utf16().collect();
    if home.is_empty() || home.len() >= MAX_PATH {
        return false;
    }
    let fold = |c: &u16| match u8::try_from(*c) {
        Ok(b) => u16::from(b.to_ascii_lowercase()),
        Err(_) => *c,
    };
    path.len() == home.len() && path.iter().map(fold).eq(home.iter().map(fold))
}

/// A copy of the SID at `sid`, in 32-bit words as a SID is aligned, so it
/// outlives the memory Windows gave it in. Its length is in its header:
/// 8 bytes and 4 per sub-authority, the count being its second byte. It
/// reads bytes, so `sid` need not be aligned. On every platform for the
/// tests, so Miri runs it.
///
/// # Safety
///
/// `sid` must point to a valid SID (as `IsValidSid` checks), all of whose
/// bytes can be read.
#[cfg(any(windows, test))]
pub(crate) unsafe fn copy_sid(sid: *const u8) -> Vec<u32> {
    // SAFETY: a valid SID has at least its 8-byte header.
    let count = unsafe { *sid.add(1) };
    let words = 2 + usize::from(count);
    let mut out = vec![0u32; words];
    // SAFETY: a valid SID is `4 * words` bytes long, and `out` has room
    // for them; the two do not overlap.
    unsafe { std::ptr::copy_nonoverlapping(sid, out.as_mut_ptr().cast::<u8>(), 4 * words) };
    out
}

#[cfg(windows)]
mod windows;

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in for `getpwnam_r` that wants a buffer of at least
    /// `needs` bytes and then puts `dir` at the buffer's end, as the real
    /// one may put it anywhere in it; how many calls it took.
    #[cfg(unix)]
    fn stand_in<'a>(
        needs: usize,
        dir: &'static [u8],
        calls: &'a mut usize,
    ) -> impl FnMut(
        *const libc::c_char,
        *mut libc::passwd,
        *mut libc::c_char,
        usize,
        *mut *mut libc::passwd,
    ) -> libc::c_int
    + 'a {
        move |name, entry, buf, len, found| {
            *calls += 1;
            assert!(!name.is_null());
            if len < needs {
                return libc::ERANGE;
            }
            let at = len - dir.len() - 1;
            // SAFETY: `buf` is writable for `len` bytes, and `dir` and its
            // NUL fit at `at`; `entry` and `found` are writable.
            unsafe {
                std::ptr::copy_nonoverlapping(dir.as_ptr(), buf.cast::<u8>().add(at), dir.len());
                *buf.add(at + dir.len()) = 0;
                (*entry).pw_dir = buf.add(at);
                *found = entry;
            }
            0
        }
    }

    /// The buffer handling around `getpwnam_r`, with a stand-in for it,
    /// so Miri checks it: the buffer grows on `ERANGE`, the directory is
    /// read while the buffer lives, and a lookup that never fits stops.
    #[cfg(unix)]
    #[test]
    fn the_home_lookup_grows_its_buffer_and_reads_the_entry() {
        let name = c"someone";
        let mut calls = 0;
        // SAFETY: the stand-in writes only where getpwnam_r may.
        let got = unsafe { unix::lookup_home(name, stand_in(4000, b"/home/someone", &mut calls)) };
        assert_eq!(got.as_deref(), Some(&b"/home/someone"[..]));
        // 1 KiB, 2 KiB, then 4 KiB fits.
        assert_eq!(calls, 3);
        let mut calls = 0;
        // SAFETY: as above.
        let got = unsafe { unix::lookup_home(name, stand_in(usize::MAX, b"/x", &mut calls)) };
        assert_eq!(got, None);
        assert_eq!(calls, 11, "1 KiB doubled up to 1 MiB");
        // No such user: 0 and no entry.
        // SAFETY: writes nothing.
        let got = unsafe { unix::lookup_home(name, |_, _, _, _, _| 0) };
        assert_eq!(got, None);
        // SAFETY: writes nothing.
        let got = unsafe { unix::lookup_home(name, |_, _, _, _, _| libc::ENOENT) };
        assert_eq!(got, None);
    }

    /// Git for Windows' `HOME` exception: raw strings, any ASCII case, no
    /// separator folding, nothing past `MAX_PATH`.
    #[test]
    fn home_is_compared_as_git_for_windows_compares_it() {
        let w = |s: &str| s.encode_utf16().collect::<Vec<_>>();
        assert!(is_home(&w("C:\\Users\\Me"), b"c:\\users\\me"));
        assert!(!is_home(&w("C:/Users/Me"), b"C:\\Users\\Me"));
        assert!(!is_home(&w("C:\\Users\\Me\\"), b"C:\\Users\\Me"));
        assert!(!is_home(&w(""), b""));
        let long = format!("C:\\{}", "a".repeat(MAX_PATH - 4));
        assert_eq!(long.len(), MAX_PATH - 1);
        assert!(is_home(&w(&long), long.as_bytes()));
        let longer = format!("{long}a");
        assert!(!is_home(&w(&longer), longer.as_bytes()));
    }

    /// A SID copied out of memory that is not aligned for it, as Miri
    /// checks: `S-1-5-21-...` with two sub-authorities is 16 bytes.
    #[test]
    fn a_sid_is_copied_whole_from_any_address() {
        let sid: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 5, 21, 0, 0, 0, 0x20, 0x02, 0, 0];
        let mut memory = vec![0xffu8; 1 + sid.len() + 3];
        memory[1..=sid.len()].copy_from_slice(&sid);
        // SAFETY: a valid SID's 16 bytes, at an odd address.
        let words = unsafe { copy_sid(memory.as_ptr().add(1)) };
        assert_eq!(words.len(), 4);
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_ne_bytes()).collect();
        assert_eq!(bytes, sid);
    }

    #[test]
    fn the_owner_or_root_with_sudo() {
        assert!(uid_owns(1000, 1000, None));
        assert!(!uid_owns(1001, 1000, None));
        // Not root: SUDO_UID changes nothing.
        assert!(!uid_owns(1001, 1000, Some(b"1001")));
        assert!(uid_owns(0, 0, None));
        assert!(uid_owns(0, 0, Some(b"1000")));
        assert!(!uid_owns(1000, 0, None));
        assert!(uid_owns(1000, 0, Some(b"1000")));
        assert!(!uid_owns(1001, 0, Some(b"1000")));
        // A SUDO_UID git cannot read leaves root trusting only root.
        assert!(!uid_owns(1000, 0, Some(b"1000x")));
        assert!(!uid_owns(1000, 0, Some(b"")));
    }

    /// `strtoul` with git's checks: the whole value, no overflow.
    #[test]
    fn sudo_uid_as_strtoul_reads_it() {
        assert_eq!(parse_sudo_uid(b"1000"), Some(1000));
        assert_eq!(parse_sudo_uid(b" 1000"), Some(1000));
        assert_eq!(parse_sudo_uid(b"+7"), Some(7));
        assert_eq!(parse_sudo_uid(b"007"), Some(7));
        assert_eq!(parse_sudo_uid(b"-1"), Some(u32::MAX));
        assert_eq!(parse_sudo_uid(b"4294967296"), Some(0));
        assert_eq!(parse_sudo_uid(b""), None);
        assert_eq!(parse_sudo_uid(b" "), None);
        assert_eq!(parse_sudo_uid(b"1000 "), None);
        assert_eq!(parse_sudo_uid(b"0x10"), None);
        assert_eq!(parse_sudo_uid(b"99999999999999999999"), None);
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn the_user_owns_what_it_makes() {
        let dir = tempfile::tempdir().unwrap();
        let name = crate::path::from_os(dir.path());
        let cx = OwnerContext::default();
        assert!(owns(&name, &cx, &mut String::new(), &mut Vec::new()));
        let missing = [&name[..], b"/missing"].concat();
        assert!(!owns(&missing, &cx, &mut String::new(), &mut Vec::new()));
    }

    /// Root owns `/`; anyone else does not, unless `SUDO_UID` says root
    /// is them, which only root reads.
    #[cfg(unix)]
    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn someone_else_s_directory_is_not_owned() {
        use std::os::unix::fs::MetadataExt;
        let root_owner = std::fs::metadata("/").unwrap().uid();
        let me = std::fs::metadata(tempfile::tempdir().unwrap().path())
            .unwrap()
            .uid();
        if root_owner == me {
            eprintln!("running as the owner of /: nothing here is someone else's");
            return;
        }
        let cx = OwnerContext {
            sudo_uid: Some(root_owner.to_string().into_bytes()),
            home: None,
        };
        assert!(!owns(b"/", &cx, &mut String::new(), &mut Vec::new()));
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "calls getpwnam_r, a foreign function Miri cannot run")]
    fn root_s_home_is_found_and_no_one_s_is_not() {
        let root = home_of(b"root").unwrap();
        if cfg!(target_os = "linux") {
            assert_eq!(root, b"/root");
        }
        assert_eq!(home_of(b"grft-no-such-user"), None);
        assert_eq!(home_of(b"a\0b"), None);
    }

    /// Whether the tests run as root, which every permission lets in.
    #[cfg(unix)]
    fn is_root() -> bool {
        use std::os::unix::fs::MetadataExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::metadata(dir.path()).unwrap().uid() == 0
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(
        miri,
        ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
    )]
    fn execute_permission_is_the_kernel_s() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        std::fs::write(&file, "").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!may_execute(&file));
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o744)).unwrap();
        assert!(may_execute(&file));
        // Execute bits for the group and others only: not for the owner,
        // which the permission bits alone could not tell (root may).
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o611)).unwrap();
        let root_user = is_root();
        assert_eq!(may_execute(&file), root_user);
        assert!(may_execute(dir.path()));
        assert!(!may_execute(&dir.path().join("missing")));
    }
}
