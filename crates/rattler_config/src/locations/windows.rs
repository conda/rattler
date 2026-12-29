//! Locating and trusting system-wide configuration files on Windows.
//!
//! `ProgramData` grants every user the right to create files and folders, and
//! the creator owns what they create. A system-wide configuration file is
//! therefore only trusted when it is owned by, and can only be modified by,
//! accounts that could also have configured the machine: the
//! `Administrators` group, `SYSTEM`, or the current user.

use std::io::{self, Read};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::ptr;

use known_folders::{KnownFolder, get_known_folder_path};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_SUCCESS, GENERIC_ALL, GENERIC_WRITE, HANDLE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, GetSecurityInfo, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, EqualSid, GetAce,
    GetTokenInformation, INHERIT_ONLY_ACE, IsWellKnownSid, OWNER_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR, PSID, TOKEN_QUERY, TOKEN_USER, TokenUser, WinBuiltinAdministratorsSid,
    WinLocalSystemSid,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_APPEND_DATA, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, FILE_WRITE_EA, WRITE_DAC,
    WRITE_OWNER,
};
use windows_sys::Win32::System::SystemServices::{
    ACCESS_ALLOWED_ACE_TYPE, ACCESS_ALLOWED_CALLBACK_ACE_TYPE,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use super::{SystemConfigError, UntrustedReason};

/// Access rights that let an account change what the file says: its
/// contents, its attributes, its permissions, its owner, or whether it
/// exists.
const WRITE_ACCESS: u32 = FILE_WRITE_DATA
    | FILE_APPEND_DATA
    | FILE_WRITE_EA
    | FILE_WRITE_ATTRIBUTES
    | DELETE
    | WRITE_DAC
    | WRITE_OWNER
    | GENERIC_WRITE
    | GENERIC_ALL;

/// The security identifier of `Everyone`, which a file without a DACL grants
/// full access to.
const EVERYONE: &str = "S-1-1-0";

/// The machine-wide application data folder, usually `C:\ProgramData`.
pub(super) fn program_data() -> PathBuf {
    get_known_folder_path(KnownFolder::ProgramData)
        .unwrap_or_else(|| PathBuf::from("C:\\ProgramData"))
}

/// Reads `path` if it is owned by, and can only be modified by, trusted
/// accounts. The security descriptor is read from the opened handle, so the
/// checked file is the file that is read.
pub(super) fn read_trusted(path: &Path) -> Result<String, SystemConfigError> {
    let mut file = fs_err::File::open(path)?;
    let security = FileSecurity::of(file.file())?;
    let trusted = TrustedAccounts::query()?;
    if !trusted.contains(security.owner) {
        return Err(SystemConfigError::Untrusted {
            path: path.to_path_buf(),
            reason: UntrustedReason::Owner(sid_to_string(security.owner)?),
        });
    }
    if let Some(account) = security.untrusted_writer(&trusted)? {
        return Err(SystemConfigError::Untrusted {
            path: path.to_path_buf(),
            reason: UntrustedReason::Writer(account),
        });
    }
    let mut content = String::new();
    file.read_to_string(&mut content)?;
    Ok(content)
}

/// The owner and DACL of an open file, backed by the file's security
/// descriptor.
struct FileSecurity {
    /// Points into `descriptor`, so it lives exactly as long as `self`.
    owner: PSID,
    /// Points into `descriptor`; null when the file has no DACL.
    dacl: *mut ACL,
    descriptor: PSECURITY_DESCRIPTOR,
}

impl FileSecurity {
    fn of(file: &std::fs::File) -> io::Result<Self> {
        let mut owner: PSID = ptr::null_mut();
        let mut dacl: *mut ACL = ptr::null_mut();
        let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
        // SAFETY: the handle is an open file borrowed from `file`, and the out
        // pointers point at the locals above. On success `descriptor` is a
        // `LocalAlloc` buffer that `owner` and `dacl` point into; `Drop` frees
        // it.
        let status = unsafe {
            GetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner,
                ptr::null_mut(),
                &mut dacl,
                ptr::null_mut(),
                &mut descriptor,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        Ok(Self {
            owner,
            dacl,
            descriptor,
        })
    }

    /// The first account that is granted write access to the file and is not
    /// trusted, as a SID string.
    fn untrusted_writer(&self, trusted: &TrustedAccounts) -> io::Result<Option<String>> {
        if self.dacl.is_null() {
            return Ok(Some(EVERYONE.to_string()));
        }
        // SAFETY: `self.dacl` is a valid ACL owned by `self.descriptor`.
        let ace_count = unsafe { (*self.dacl).AceCount };
        for index in 0..u32::from(ace_count) {
            let mut ace: *mut core::ffi::c_void = ptr::null_mut();
            // SAFETY: `index` is below the ACL's ACE count, and `ace` is a
            // valid out pointer.
            if unsafe { GetAce(self.dacl, index, &mut ace) } == 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: every ACE starts with an `ACE_HEADER`.
            let header = unsafe { *ace.cast::<ACE_HEADER>() };
            let ace_type = u32::from(header.AceType);
            // Deny entries only remove access, and inherit-only entries apply
            // to children of a folder, not to the file itself.
            if (ace_type != ACCESS_ALLOWED_ACE_TYPE && ace_type != ACCESS_ALLOWED_CALLBACK_ACE_TYPE)
                || u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0
            {
                continue;
            }
            // SAFETY: allowed and allowed-callback ACEs both start with the
            // `ACCESS_ALLOWED_ACE` layout, whose `SidStart` is the first
            // field of the trustee's SID.
            let (mask, sid) = unsafe {
                let allowed = ace.cast::<ACCESS_ALLOWED_ACE>();
                (
                    (*allowed).Mask,
                    ptr::addr_of_mut!((*allowed).SidStart).cast::<core::ffi::c_void>(),
                )
            };
            if mask & WRITE_ACCESS != 0 && !trusted.contains(sid) {
                return sid_to_string(sid).map(Some);
            }
        }
        Ok(None)
    }
}

impl Drop for FileSecurity {
    fn drop(&mut self) {
        // SAFETY: `descriptor` was allocated by `GetSecurityInfo`, and `owner`
        // and `dacl`, which point into it, are not used after this call.
        unsafe { LocalFree(self.descriptor) };
    }
}

/// The accounts that may configure every user of the machine.
struct TrustedAccounts {
    current_user: CurrentUser,
}

impl TrustedAccounts {
    fn query() -> io::Result<Self> {
        Ok(Self {
            current_user: CurrentUser::query()?,
        })
    }

    /// Whether `sid` is the `Administrators` group, `SYSTEM`, or the current
    /// user. `sid` must be a valid SID.
    fn contains(&self, sid: PSID) -> bool {
        // SAFETY: the caller passes a valid SID, and the current user's SID is
        // owned by `self.current_user`.
        unsafe {
            IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0
                || IsWellKnownSid(sid, WinLocalSystemSid) != 0
                || EqualSid(sid, self.current_user.sid()) != 0
        }
    }
}

/// A SID in its string form, such as `S-1-5-21-…-1001`. `sid` must be a
/// valid SID.
fn sid_to_string(sid: PSID) -> io::Result<String> {
    let mut wide: *mut u16 = ptr::null_mut();
    // SAFETY: the caller passes a valid SID; on success `wide` is a
    // NUL-terminated `LocalAlloc` string that is freed below.
    if unsafe { ConvertSidToStringSidW(sid, &mut wide) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `wide` is NUL-terminated, so every read up to and including the
    // terminator is in bounds.
    let length = (0..).take_while(|&i| unsafe { *wide.add(i) } != 0).count();
    // SAFETY: the first `length` elements of `wide` are initialized.
    let string = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(wide, length) });
    // SAFETY: `wide` was allocated by `ConvertSidToStringSidW` and is not used
    // after this call.
    unsafe { LocalFree(wide.cast()) };
    Ok(string)
}

/// The user the current process runs as, read from its access token.
struct CurrentUser {
    /// A `TOKEN_USER` followed by the SID it points to. Stored as `u64`s so
    /// the buffer is aligned for `TOKEN_USER`.
    buffer: Vec<u64>,
}

impl CurrentUser {
    fn query() -> io::Result<Self> {
        let mut token: HANDLE = ptr::null_mut();
        // SAFETY: `GetCurrentProcess` returns a pseudo handle that needs no
        // closing, and `token` is a valid out pointer.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let result = Self::from_token(token);
        // SAFETY: `token` was opened above and is not used after this call.
        unsafe { CloseHandle(token) };
        result
    }

    fn from_token(token: HANDLE) -> io::Result<Self> {
        let mut size = 0u32;
        // SAFETY: a null buffer of length zero only queries the required size.
        unsafe { GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut size) };
        let mut buffer = vec![0u64; (size as usize).div_ceil(size_of::<u64>())];
        // SAFETY: `buffer` holds at least `size` writable, aligned bytes.
        let succeeded = unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                size,
                &mut size,
            )
        };
        if succeeded == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { buffer })
    }

    fn sid(&self) -> PSID {
        // SAFETY: `from_token` filled `buffer` with a `TOKEN_USER` whose SID
        // points into the same buffer.
        unsafe { (*self.buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }
}
