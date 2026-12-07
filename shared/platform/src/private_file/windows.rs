//! Windows handle checks and private creation for protected files, folders and
//! the daemon's control pipe.
use std::{
    ffi::{c_void, OsString},
    fs::{File, OpenOptions},
    io,
    mem::{size_of, MaybeUninit},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, RawHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr,
};

const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
const FILE_ATTRIBUTE_TEMPORARY: u32 = 0x0100;
const DELETE: u32 = 0x0001_0000;
const MOVEFILE_WRITE_THROUGH: u32 = 0x0008;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
const TOKEN_QUERY: u32 = 0x0008;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const FILE_SHARE_ALL: u32 = 7;
const CREATE_NEW: u32 = 1;
const FILE_STANDARD_INFO_CLASS: i32 = 1;
const TOKEN_USER_CLASS: i32 = 1;
const SE_FILE_OBJECT: i32 = 1;
const OWNER_AND_DACL_SECURITY_INFORMATION: u32 = 0x0005;
const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
const ACCESS_DENIED_ACE_TYPE: u8 = 1;
const SDDL_REVISION_1: u32 = 1;

#[repr(C)]
struct AceHeader {
    kind: u8,
    flags: u8,
    size: u16,
}

#[repr(C)]
struct AccessAllowedAce {
    header: AceHeader,
    mask: u32,
    sid_start: u32,
}

#[repr(C)]
struct SecurityAttributes {
    length: u32,
    descriptor: *mut c_void,
    inherit_handle: i32,
}

#[repr(C)]
struct FileStandardInfo {
    allocation_size: i64,
    end_of_file: i64,
    number_of_links: u32,
    delete_pending: u8,
    directory: u8,
}

#[repr(C)]
struct FileTime {
    low: u32,
    high: u32,
}

#[repr(C)]
struct ByHandleFileInformation {
    attributes: u32,
    created: FileTime,
    accessed: FileTime,
    written: FileTime,
    volume_serial: u32,
    size_high: u32,
    size_low: u32,
    links: u32,
    index_high: u32,
    index_low: u32,
}

#[repr(C)]
struct Acl {
    revision: u8,
    reserved: u8,
    size: u16,
    ace_count: u16,
    reserved2: u16,
}

#[repr(C)]
struct TokenUser {
    sid: *mut c_void,
    attributes: u32,
}

// Only the OS calls needed to check a file and set its ACL at creation.
#[link(name = "advapi32")]
extern "system" {
    fn GetTokenInformation(
        token: RawHandle,
        class: i32,
        information: *mut c_void,
        length: u32,
        returned: *mut u32,
    ) -> i32;
    fn GetSecurityInfo(
        handle: RawHandle,
        object_type: i32,
        information: u32,
        owner: *mut *mut c_void,
        group: *mut *mut c_void,
        dacl: *mut *mut Acl,
        sacl: *mut *mut Acl,
        descriptor: *mut *mut c_void,
    ) -> u32;
    fn GetAce(acl: *const Acl, index: u32, ace: *mut *mut c_void) -> i32;
    fn EqualSid(first: *mut c_void, second: *mut c_void) -> i32;
    fn ConvertSidToStringSidW(sid: *mut c_void, string: *mut *mut u16) -> i32;
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
        string: *const u16,
        revision: u32,
        descriptor: *mut *mut c_void,
        size: *mut u32,
    ) -> i32;
    fn OpenProcessToken(process: RawHandle, access: u32, token: *mut RawHandle) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn LocalFree(memory: *mut c_void) -> *mut c_void;
    fn CreateFileW(
        path: *const u16,
        access: u32,
        share: u32,
        security: *const SecurityAttributes,
        disposition: u32,
        flags: u32,
        template: RawHandle,
    ) -> RawHandle;
    fn GetFileInformationByHandleEx(
        handle: RawHandle,
        class: i32,
        info: *mut c_void,
        size: u32,
    ) -> i32;
    fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    fn GetFileInformationByHandle(handle: RawHandle, info: *mut ByHandleFileInformation) -> i32;
    fn GetFinalPathNameByHandleW(handle: RawHandle, path: *mut u16, length: u32, flags: u32)
        -> u32;
    fn GetDiskFreeSpaceExW(
        folder: *const u16,
        available: *mut u64,
        total: *mut u64,
        free: *mut u64,
    ) -> i32;
    fn CreateDirectoryW(path: *const u16, security: *const SecurityAttributes) -> i32;
    fn GetNamedPipeClientProcessId(pipe: RawHandle, process_id: *mut u32) -> i32;
    fn OpenProcess(access: u32, inherit: i32, process_id: u32) -> RawHandle;
    fn CloseHandle(handle: RawHandle) -> i32;
}

struct LocalMemory(*mut c_void);

impl Drop for LocalMemory {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: This pointer was allocated by a Win32 function that uses LocalFree.
            unsafe { LocalFree(self.0) };
        }
    }
}

impl LocalMemory {
    fn from_sddl(sddl: &str) -> io::Result<Self> {
        let wide: Vec<u16> = sddl.encode_utf16().chain(Some(0)).collect();
        let mut descriptor = Self(ptr::null_mut());
        // SAFETY: The string is NUL terminated; the out pointer is writable.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor.0,
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(descriptor)
    }
}

fn with_user_sid<T>(use_sid: impl FnOnce(*mut c_void) -> io::Result<T>) -> io::Result<T> {
    // GetCurrentProcessToken() is a pseudo handle and must not be closed.
    with_token_user_sid(-4_isize as RawHandle, use_sid)
}

/// The user SID of an access token the caller keeps open for the call.
fn with_token_user_sid<T>(
    token: RawHandle,
    use_sid: impl FnOnce(*mut c_void) -> io::Result<T>,
) -> io::Result<T> {
    // TokenUser's SID is stored in the same buffer and can take up to 68 bytes.
    #[repr(C)]
    struct UserBuffer {
        user: TokenUser,
        sid: [u32; 17],
    }
    let mut buffer = MaybeUninit::<UserBuffer>::uninit();
    let mut returned = 0;
    // SAFETY: The aligned buffer and returned length are writable. On success
    // the SID pointer is valid until the buffer is dropped after the callback.
    unsafe {
        if GetTokenInformation(
            token,
            TOKEN_USER_CLASS,
            buffer.as_mut_ptr().cast(),
            size_of::<UserBuffer>() as u32,
            &mut returned,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        use_sid((*buffer.as_ptr()).user.sid)
    }
}

fn user_sid_string() -> io::Result<String> {
    with_user_sid(|sid| {
        let mut wide = ptr::null_mut();
        // SAFETY: The callback holds a valid user SID; wide is an out pointer.
        if unsafe { ConvertSidToStringSidW(sid, &mut wide) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let _memory = LocalMemory(wide.cast());
        let mut len = 0;
        // SAFETY: The successful call returned a NUL-terminated UTF-16 string.
        unsafe {
            while *wide.add(len) != 0 {
                len += 1;
            }
            Ok(String::from_utf16_lossy(std::slice::from_raw_parts(
                wide, len,
            )))
        }
    })
}

pub(super) fn open(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    validate(&file)?;
    Ok(file)
}

pub(super) fn validate(file: &File) -> io::Result<()> {
    let denied = || {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "expected a singly linked regular file with access restricted to its owner",
        )
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(denied());
    }
    let handle = file.as_raw_handle();
    let mut info = MaybeUninit::<FileStandardInfo>::uninit();
    // SAFETY: The handle is live and info is a writable FILE_STANDARD_INFO buffer.
    if unsafe {
        GetFileInformationByHandleEx(
            handle,
            FILE_STANDARD_INFO_CLASS,
            info.as_mut_ptr().cast(),
            size_of::<FileStandardInfo>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: The preceding call succeeded and initialized the link count.
    if unsafe { (*info.as_ptr()).number_of_links } != 1 {
        return Err(denied());
    }
    owner_only(handle, denied)
}

/// An open folder: a real folder, not a junction or a symlink, owned by this
/// user and open to no one else.
pub(super) fn validate_directory(folder: &File) -> io::Result<()> {
    let denied = || {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "expected a folder, not a link, with access restricted to its owner",
        )
    };
    let metadata = folder.metadata()?;
    if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(denied());
    }
    owner_only(folder.as_raw_handle(), denied)
}

/// The handle's object is owned by this user, and only this user is allowed in.
fn owner_only(handle: RawHandle, denied: impl Fn() -> io::Error) -> io::Result<()> {
    with_user_sid(|user| {
        let mut descriptor = LocalMemory(ptr::null_mut());
        let mut owner = ptr::null_mut();
        let mut dacl = ptr::null_mut();
        // SAFETY: The handle is live, and the requested out pointers are writable.
        let status = unsafe {
            GetSecurityInfo(
                handle,
                SE_FILE_OBJECT,
                OWNER_AND_DACL_SECURITY_INFORMATION,
                &mut owner,
                ptr::null_mut(),
                &mut dacl,
                ptr::null_mut(),
                &mut descriptor.0,
            )
        };
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        // SAFETY: The descriptor owns the returned ACL, ACEs and SIDs until
        // validation ends. GetAce returns a valid header; the SID layout
        // below is used only for simple allow ACEs with room for a SID.
        unsafe {
            if owner.is_null() || dacl.is_null() || EqualSid(owner, user) == 0 {
                return Err(denied());
            }
            for index in 0..u32::from((*dacl).ace_count) {
                let mut ace = ptr::null_mut();
                if GetAce(dacl, index, &mut ace) == 0 {
                    return Err(io::Error::last_os_error());
                }
                let header = &*ace.cast::<AceHeader>();
                match header.kind {
                    ACCESS_DENIED_ACE_TYPE => {}
                    ACCESS_ALLOWED_ACE_TYPE => {
                        // SidStart is the first four bytes of an at least
                        // eight-byte SID, followed by its subauthorities.
                        if usize::from(header.size) < size_of::<AccessAllowedAce>() + 4 {
                            return Err(denied());
                        }
                        let sid = ptr::addr_of_mut!((*ace.cast::<AccessAllowedAce>()).sid_start);
                        let subauthorities = usize::from(*sid.cast::<u8>().add(1));
                        if usize::from(header.size)
                            < size_of::<AccessAllowedAce>() + 4 + subauthorities * 4
                            || EqualSid(sid.cast(), user) == 0
                        {
                            return Err(denied());
                        }
                    }
                    _ => return Err(denied()),
                }
            }
        }
        Ok(())
    })
}

/// Open an existing private file for reading and writing, or create it
/// owner-only when `create` is set and nothing is there yet.
pub(super) fn open_rw(path: &Path, create: bool) -> io::Result<File> {
    let open = || {
        OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
    };
    let file = match open() {
        Err(error) if create && error.kind() == io::ErrorKind::NotFound => {
            match create_private_new(path) {
                Ok(file) => file,
                // Another opener created it first; check theirs like any other.
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => open()?,
                Err(error) => return Err(error),
            }
        }
        result => result?,
    };
    validate(&file)?;
    Ok(file)
}

/// Create one folder that only this user can open. Its files and folders
/// inherit the same owner-only access.
pub(super) fn create_private_directory(path: &Path) -> io::Result<()> {
    let user = user_sid_string()?;
    let descriptor = LocalMemory::from_sddl(&format!("O:{user}D:P(A;OICI;FA;;;{user})"))?;
    let path = wide_path(path)?;
    let attributes = SecurityAttributes {
        length: size_of::<SecurityAttributes>() as u32,
        descriptor: descriptor.0,
        inherit_handle: 0,
    };
    // SAFETY: The path is NUL terminated and the security descriptor stays live.
    if unsafe { CreateDirectoryW(path.as_ptr(), &attributes) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// An existing folder, opened without following a reparse point (a junction
/// or a symlink).
pub(super) fn check_directory(path: &Path) -> io::Result<()> {
    let folder = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let metadata = folder.metadata()?;
    if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "expected a folder, not a link or a file",
        ));
    }
    Ok(())
}

/// Security for a named pipe that only this user can open. Create it once and
/// pass [`OwnerOnlySecurity::attributes`] to every instance of the pipe.
pub struct OwnerOnlySecurity {
    // Owns the descriptor that `attributes` points at.
    _descriptor: LocalMemory,
    attributes: SecurityAttributes,
}

// SAFETY: The descriptor is LocalAlloc memory that nothing writes after
// creation; Windows only reads it while creating a pipe instance.
unsafe impl Send for OwnerOnlySecurity {}
// SAFETY: As above, shared use only reads it.
unsafe impl Sync for OwnerOnlySecurity {}

impl OwnerOnlySecurity {
    pub fn new() -> io::Result<Self> {
        let user = user_sid_string()?;
        let descriptor = LocalMemory::from_sddl(&format!("O:{user}D:P(A;;GA;;;{user})"))?;
        let attributes = SecurityAttributes {
            length: size_of::<SecurityAttributes>() as u32,
            descriptor: descriptor.0,
            inherit_handle: 0,
        };
        Ok(Self {
            _descriptor: descriptor,
            attributes,
        })
    }

    /// A `SECURITY_ATTRIBUTES` pointer, valid while `self` lives.
    pub fn attributes(&self) -> *mut c_void {
        ptr::addr_of!(self.attributes).cast_mut().cast()
    }
}

/// Whether the process at the other end of a connected pipe runs as this
/// user. A process whose user can't be read counts as someone else.
pub fn pipe_client_is_owner(pipe: RawHandle) -> io::Result<bool> {
    let mut process_id = 0;
    // SAFETY: The caller's pipe handle is live; the out pointer is writable.
    if unsafe { GetNamedPipeClientProcessId(pipe, &mut process_id) } == 0 {
        return Err(io::Error::last_os_error());
    }
    struct Handle(RawHandle);
    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: This handle was opened below and is closed once.
            unsafe { CloseHandle(self.0) };
        }
    }
    // SAFETY: Plain query access to a process id; null means failure.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id) };
    if process.is_null() {
        return Ok(false);
    }
    let process = Handle(process);
    let mut token = ptr::null_mut();
    // SAFETY: The process handle is live; the out pointer is writable.
    if unsafe { OpenProcessToken(process.0, TOKEN_QUERY, &mut token) } == 0 {
        return Ok(false);
    }
    let token = Handle(token);
    with_user_sid(|user| {
        with_token_user_sid(token.0, |peer| {
            // SAFETY: Both SIDs stay valid for the duration of these callbacks.
            Ok(unsafe { EqualSid(peer, user) } != 0)
        })
    })
}

pub(super) fn create_private_new(path: &Path) -> io::Result<File> {
    let user = user_sid_string()?;
    // Set the owner and a protected, non-inherited DACL at inode creation.
    let descriptor = LocalMemory::from_sddl(&format!("O:{user}D:P(A;;FA;;;{user})"))?;
    create_new(path, &descriptor, 0, 0)
}

/// A new owner-only file that Windows removes when its last handle closes.
pub(super) fn create_private_temporary(path: &Path) -> io::Result<File> {
    let user = user_sid_string()?;
    let descriptor = LocalMemory::from_sddl(&format!("O:{user}D:P(A;;FA;;;{user})"))?;
    create_new(
        path,
        &descriptor,
        DELETE,
        FILE_FLAG_DELETE_ON_CLOSE | FILE_ATTRIBUTE_TEMPORARY,
    )
}

fn create_new(path: &Path, descriptor: &LocalMemory, access: u32, flags: u32) -> io::Result<File> {
    let path = wide_path(path)?;
    let attributes = SecurityAttributes {
        length: size_of::<SecurityAttributes>() as u32,
        descriptor: descriptor.0,
        inherit_handle: 0,
    };
    // SAFETY: The path is NUL terminated and the security descriptor stays live.
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            GENERIC_READ | GENERIC_WRITE | access,
            FILE_SHARE_ALL,
            &attributes,
            CREATE_NEW,
            FILE_FLAG_OPEN_REPARSE_POINT | flags,
            ptr::null_mut(),
        )
    };
    if handle == -1_isize as RawHandle {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateFileW returned a new owned file handle.
    Ok(unsafe { File::from_raw_handle(handle) })
}

pub(super) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    let from = wide_path(from)?;
    let to = wide_path(to)?;
    // SAFETY: Both paths are NUL terminated. Without the replace and copy
    // flags an existing name is refused; write-through returns only once the
    // new name is on disk, as syncing the folder does on Unix.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Which file a handle names: its volume, its index on that volume and how
/// many names it has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileIdentity {
    pub volume: u64,
    pub index: u64,
    pub links: u32,
}

pub fn file_identity(file: &File) -> io::Result<FileIdentity> {
    let mut info = MaybeUninit::<ByHandleFileInformation>::uninit();
    // SAFETY: The handle is live and info is a writable BY_HANDLE_FILE_INFORMATION.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: The call succeeded and filled every field.
    let info = unsafe { info.assume_init() };
    Ok(FileIdentity {
        volume: info.volume_serial.into(),
        index: u64::from(info.index_high) << 32 | u64::from(info.index_low),
        links: info.links,
    })
}

/// The full path Windows has for an open file or folder, with every junction
/// and link on the way resolved, written as people write paths.
pub fn final_path(file: &File) -> io::Result<PathBuf> {
    Ok(plain_path(&verbatim_path(file)?))
}

/// `path` as people write it, `C:\…` or `\\server\share\…`, instead of the
/// `\\?\` form Windows reports. Std adds that form back where a long path
/// needs it. A name Windows only keeps in that form, such as one ending in a
/// dot, opens something else without it, so callers that compare final paths
/// refuse it rather than read the wrong file.
pub fn plain_path(path: &Path) -> PathBuf {
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return path.to_owned();
    };
    let mut plain = match prefix.kind() {
        Prefix::VerbatimDisk(disk) => PathBuf::from(format!("{}:\\", char::from(disk))),
        Prefix::VerbatimUNC(server, share) => {
            let mut text = OsString::from(r"\\");
            text.push(server);
            text.push(r"\");
            text.push(share);
            text.push(r"\");
            PathBuf::from(text)
        }
        _ => return path.to_owned(),
    };
    plain.extend(parts.filter(|part| !matches!(part, Component::RootDir)));
    plain
}

fn verbatim_path(file: &File) -> io::Result<PathBuf> {
    let mut buffer = vec![0u16; 512];
    loop {
        // SAFETY: The handle is live and the buffer is writable for its length.
        // Flags 0 ask for the normalized name with its drive letter.
        let length = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                0,
            )
        } as usize;
        if length == 0 {
            return Err(io::Error::last_os_error());
        }
        if length < buffer.len() {
            buffer.truncate(length);
            return Ok(PathBuf::from(OsString::from_wide(&buffer)));
        }
        // Too small: the length is the size needed, NUL included.
        buffer.resize(length, 0);
    }
}

/// Bytes this user may still write on the volume that holds `file`.
pub fn available_space(file: &File) -> io::Result<u64> {
    // The `\\?\` form, so a long path needs no help from std here.
    let mut folder = verbatim_path(file)?;
    if !file.metadata()?.is_dir() {
        folder.pop();
    }
    let mut wide: Vec<u16> = folder.as_os_str().encode_wide().collect();
    if wide.last() != Some(&u16::from(b'\\')) {
        wide.push(u16::from(b'\\'));
    }
    wide.push(0);
    let mut available = 0;
    // SAFETY: The folder is NUL terminated and the one out pointer is writable.
    if unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut available,
            ptr::null_mut(),
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(available)
}

fn wide_path(path: &Path) -> io::Result<Vec<u16>> {
    let absolute = std::path::absolute(path)?;
    let raw: Vec<u16> = absolute.as_os_str().encode_wide().collect();
    if raw.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path contains NUL",
        ));
    }
    // Preserve long drive and UNC paths, including on builds not opted out of MAX_PATH.
    let (prefix, skip) = match absolute.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(_) if raw.len() >= 248 => (r"\\?\", 0),
            Prefix::UNC(..) if raw.len() >= 248 => (r"\\?\UNC\", 2),
            _ => ("", 0),
        },
        _ => ("", 0),
    };
    Ok(prefix
        .encode_utf16()
        .chain(raw.into_iter().skip(skip))
        .chain(Some(0))
        .collect())
}

#[cfg(test)]
pub(super) fn assert_unsafe_files_are_refused(path: &Path) {
    let alias = path.with_extension("link");
    std::fs::hard_link(path, &alias).unwrap();
    assert_eq!(
        open(path).unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    std::fs::remove_file(alias).unwrap();

    let user = user_sid_string().unwrap();
    let broad = path.with_extension("shared");
    let descriptor =
        LocalMemory::from_sddl(&format!("O:{user}D:P(A;;FA;;;{user})(A;;FR;;;WD)")).unwrap();
    drop(create_new(&broad, &descriptor, 0, 0).unwrap());
    assert_eq!(
        open(&broad).unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
}

#[cfg(test)]
mod tests {
    use super::plain_path;
    use std::path::Path;

    #[test]
    fn plain_paths_lose_only_the_verbatim_prefix() {
        let plain = |path: &str| plain_path(Path::new(path));
        assert_eq!(
            plain(r"\\?\C:\Users\me\kanto"),
            Path::new(r"C:\Users\me\kanto")
        );
        assert_eq!(plain(r"\\?\C:\"), Path::new(r"C:\"));
        assert_eq!(
            plain(r"\\?\UNC\server\share\kanto"),
            Path::new(r"\\server\share\kanto")
        );
        // A volume with no drive letter has no other form.
        let volume = r"\\?\Volume{1b3b1146-4076-11e1-84aa-806e6f6e6963}\kanto";
        assert_eq!(plain(volume), Path::new(volume));
        assert_eq!(plain(r"C:\kanto"), Path::new(r"C:\kanto"));
    }
}
