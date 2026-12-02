//! Locating and trusting system-wide configuration files on Windows.
//!
//! `ProgramData` grants every user the right to create files and folders, and
//! the creator owns what they create. A system-wide configuration file is
//! therefore only trusted when its owner could also have configured the
//! machine: the `Administrators` group, `SYSTEM`, or the current user.

use std::io::{self, Read};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::ptr;

use known_folders::{KnownFolder, get_known_folder_path};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, GetSecurityInfo, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    EqualSid, GetTokenInformation, IsWellKnownSid, OWNER_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR, PSID, TOKEN_QUERY, TOKEN_USER, TokenUser, WinBuiltinAdministratorsSid,
    WinLocalSystemSid,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use super::SystemConfigError;

/// The machine-wide application data folder, usually `C:\ProgramData`.
pub(super) fn program_data() -> PathBuf {
    get_known_folder_path(KnownFolder::ProgramData)
        .unwrap_or_else(|| PathBuf::from("C:\\ProgramData"))
}

/// Reads `path` if it is owned by a trusted principal. The owner is read from
/// the opened handle, so the checked file is the file that is read.
pub(super) fn read_trusted(path: &Path) -> Result<String, SystemConfigError> {
    let mut file = fs_err::File::open(path)?;
    let owner = FileOwner::of(file.file())?;
    if !owner.is_trusted()? {
        return Err(SystemConfigError::Untrusted {
            path: path.to_path_buf(),
            owner: owner.to_sid_string()?,
        });
    }
    let mut content = String::new();
    file.read_to_string(&mut content)?;
    Ok(content)
}

/// The owner of an open file, backed by the file's security descriptor.
struct FileOwner {
    /// Points into `descriptor`, so it lives exactly as long as `self`.
    sid: PSID,
    descriptor: PSECURITY_DESCRIPTOR,
}

impl FileOwner {
    fn of(file: &std::fs::File) -> io::Result<Self> {
        let mut sid: PSID = ptr::null_mut();
        let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
        // SAFETY: the handle is an open file borrowed from `file`, and the out
        // pointers point at the locals above. On success `descriptor` is a
        // `LocalAlloc` buffer that `sid` points into; `Drop` frees it.
        let status = unsafe {
            GetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &mut sid,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut descriptor,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        Ok(Self { sid, descriptor })
    }

    fn is_trusted(&self) -> io::Result<bool> {
        // SAFETY: `self.sid` is a valid SID owned by `self.descriptor`.
        let is_privileged = unsafe {
            IsWellKnownSid(self.sid, WinBuiltinAdministratorsSid) != 0
                || IsWellKnownSid(self.sid, WinLocalSystemSid) != 0
        };
        if is_privileged {
            return Ok(true);
        }
        let current_user = CurrentUser::query()?;
        // SAFETY: both SIDs are valid for the duration of the call; the
        // current user's SID is owned by `current_user`.
        Ok(unsafe { EqualSid(self.sid, current_user.sid()) } != 0)
    }

    /// The owner in its string form, such as `S-1-5-21-…-1001`.
    fn to_sid_string(&self) -> io::Result<String> {
        let mut wide: *mut u16 = ptr::null_mut();
        // SAFETY: `self.sid` is a valid SID; on success `wide` is a
        // NUL-terminated `LocalAlloc` string that is freed below.
        if unsafe { ConvertSidToStringSidW(self.sid, &mut wide) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `wide` is NUL-terminated, so every read up to and including
        // the terminator is in bounds.
        let length = (0..).take_while(|&i| unsafe { *wide.add(i) } != 0).count();
        // SAFETY: the first `length` elements of `wide` are initialized.
        let sid = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(wide, length) });
        // SAFETY: `wide` was allocated by `ConvertSidToStringSidW` and is not
        // used after this call.
        unsafe { LocalFree(wide.cast()) };
        Ok(sid)
    }
}

impl Drop for FileOwner {
    fn drop(&mut self) {
        // SAFETY: `descriptor` was allocated by `GetSecurityInfo`, and `sid`,
        // which points into it, is not used after this call.
        unsafe { LocalFree(self.descriptor) };
    }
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
