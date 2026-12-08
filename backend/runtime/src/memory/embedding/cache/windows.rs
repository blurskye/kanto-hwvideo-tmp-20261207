//! Windows opens each cache component relative to the already-opened parent.
use std::{
    ffi::{c_void, OsStr},
    fs::{File, Metadata, OpenOptions},
    io,
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, RawHandle},
    },
    path::Path,
    ptr,
};

const FILE_TRAVERSE: u32 = 0x20;
const FILE_READ_ATTRIBUTES: u32 = 0x80;
const SYNCHRONIZE: u32 = 0x0010_0000;
const DELETE: u32 = 0x0001_0000;
const DIRECTORY_ACCESS: u32 = FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
const FILE_GENERIC_READ: u32 = 0x0012_0089;
const FILE_SHARE_ALL: u32 = 7; // read, write and delete
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
const FILE_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FILE_SYNCHRONOUS_IO_NONALERT: u32 = 0x20;
const FILE_DIRECTORY_FILE: u32 = 1;
const FILE_NON_DIRECTORY_FILE: u32 = 0x40;
const OBJ_CASE_INSENSITIVE: u32 = 0x40;
const OBJ_DONT_REPARSE: u32 = 0x1000;
const FILE_DISPOSITION_INFO: i32 = 4;
const FILE_ID_INFO: i32 = 18;

#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *const u16,
}

#[repr(C)]
struct ObjectAttributes {
    length: u32,
    root_directory: RawHandle,
    object_name: *const UnicodeString,
    attributes: u32,
    security_descriptor: *const c_void,
    security_quality_of_service: *const c_void,
}

#[repr(C)]
struct IoStatusBlock {
    status_or_pointer: usize,
    information: usize,
}

#[repr(C)]
struct FileIdInfo {
    volume: u64,
    id: [u8; 16],
}

#[repr(C)]
struct ByHandleFileInformation {
    attributes: u32,
    times: [u32; 6],
    volume: u32,
    size: [u32; 2],
    links: u32,
    index_high: u32,
    index_low: u32,
}

#[link(name = "ntdll")]
extern "system" {
    fn NtOpenFile(
        handle: *mut RawHandle,
        access: u32,
        attributes: *const ObjectAttributes,
        status: *mut IoStatusBlock,
        share: u32,
        options: u32,
    ) -> i32;
    fn RtlNtStatusToDosError(status: i32) -> u32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetFileInformationByHandle(handle: RawHandle, info: *mut ByHandleFileInformation) -> i32;
    fn GetFileInformationByHandleEx(
        handle: RawHandle,
        class: i32,
        info: *mut c_void,
        size: u32,
    ) -> i32;
    fn SetFileInformationByHandle(
        handle: RawHandle,
        class: i32,
        info: *const c_void,
        size: u32,
    ) -> i32;
}

pub(in super::super) fn open_root(path: &Path) -> io::Result<File> {
    // The configured installation root itself is trusted, as on Unix.
    OpenOptions::new()
        .access_mode(DIRECTORY_ACCESS)
        .share_mode(FILE_SHARE_ALL)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
}

pub(in super::super) fn open_child(
    parent: &File,
    name: &OsStr,
    directory: bool,
) -> io::Result<File> {
    open(parent, name, directory, 0)
}

fn open(parent: &File, name: &OsStr, directory: bool, extra_access: u32) -> io::Result<File> {
    let name: Vec<u16> = name.encode_wide().collect();
    if name.is_empty()
        || name.iter().any(|&c| matches!(c, 0 | 0x2f | 0x5c | 0x3a))
        || name == [0x2e]
        || name == [0x2e, 0x2e]
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let length =
        u16::try_from(name.len() * size_of::<u16>()).map_err(|_| io::ErrorKind::InvalidInput)?;
    let name = UnicodeString {
        length,
        maximum_length: length,
        buffer: name.as_ptr(),
    };
    let attributes = ObjectAttributes {
        length: size_of::<ObjectAttributes>() as u32,
        root_directory: parent.as_raw_handle(),
        object_name: &name,
        attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
        security_descriptor: ptr::null(),
        security_quality_of_service: ptr::null(),
    };
    let mut status = IoStatusBlock {
        status_or_pointer: 0,
        information: 0,
    };
    let mut handle = ptr::null_mut();
    let (access, kind) = if directory {
        (DIRECTORY_ACCESS, FILE_DIRECTORY_FILE)
    } else {
        (FILE_GENERIC_READ, FILE_NON_DIRECTORY_FILE)
    };
    // SAFETY: The parent handle and name buffer live through this synchronous
    // call. The attributes and output pointers match the native layouts.
    let result = unsafe {
        NtOpenFile(
            &mut handle,
            access | extra_access,
            &attributes,
            &mut status,
            FILE_SHARE_ALL,
            kind | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
        )
    };
    if result < 0 {
        // SAFETY: The conversion accepts any NTSTATUS value.
        let code = unsafe { RtlNtStatusToDosError(result) };
        return Err(io::Error::from_raw_os_error(code as i32));
    }
    // SAFETY: A successful open returns a new owned handle.
    let file = unsafe { File::from_raw_handle(handle) };
    let metadata = file.metadata()?;
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (directory && !metadata.is_dir())
        || (!directory && !metadata.is_file())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid local embedding cache entry.",
        ));
    }
    Ok(file)
}

pub(in super::super) fn file_id(file: &File, _: &Metadata) -> io::Result<(u64, u128)> {
    let mut info = FileIdInfo {
        volume: 0,
        id: [0; 16],
    };
    // SAFETY: The live handle and writable buffer match FileIdInfo.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FILE_ID_INFO,
            ptr::from_mut(&mut info).cast(),
            size_of::<FileIdInfo>() as u32,
        )
    };
    if ok != 0 {
        return Ok((info.volume, u128::from_ne_bytes(info.id)));
    }
    // FAT and some network filesystems do not supply a 128-bit file ID.
    let mut info = std::mem::MaybeUninit::<ByHandleFileInformation>::uninit();
    // SAFETY: The handle is live and the buffer is writable; success fills it.
    let info = unsafe {
        if GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) == 0 {
            return Err(io::Error::last_os_error());
        }
        info.assume_init()
    };
    let id = (u128::from(info.index_high) << 32) | u128::from(info.index_low);
    Ok((u64::from(info.volume), id))
}

pub(in super::super) fn remove_child(
    parent: &File,
    name: &OsStr,
    directory: bool,
) -> io::Result<()> {
    let file = open(parent, name, directory, DELETE)?;
    let delete: u8 = 1; // FILE_DISPOSITION_INFO.DeleteFile is a BOOLEAN.
                        // SAFETY: The live handle was opened with DELETE access and the buffer
                        // holds the corresponding Win32 disposition structure.
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FILE_DISPOSITION_INFO,
            ptr::from_ref(&delete).cast(),
            size_of::<u8>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
