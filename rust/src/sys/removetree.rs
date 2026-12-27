//! Folder removal that walks by file descriptor, so a folder swapped for a link during the walk is never followed.
//! Each folder is opened with `openat` (`O_DIRECTORY | O_NOFOLLOW`) relative to its parent's descriptor, and each
//! entry goes with `unlinkat`. A folder the user owns that refuses a removal gets `u+rwx` once, on the open descriptor.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::fs::File;
use std::io::{Error, ErrorKind, Result};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

#[cfg(target_os = "macos")]
mod c {
    pub const O_NOFOLLOW: i32 = 0x100;
    pub const O_DIRECTORY: i32 = 0x10_0000;
    pub const O_CLOEXEC: i32 = 0x100_0000;
    pub const AT_REMOVEDIR: i32 = 0x80;
    pub const ELOOP: i32 = 62;
    pub const AT_FDCWD: i32 = -2;
    #[repr(C)]
    pub struct Dirent {
        pub ino: u64,
        pub seekoff: u64,
        pub reclen: u16,
        pub namlen: u16,
        pub typ: u8,
        pub name: [std::ffi::c_char; 1024],
    }
}

#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
mod c {
    pub const O_NOFOLLOW: i32 = 0o100_000;
    pub const O_DIRECTORY: i32 = 0o40_000;
    pub const O_CLOEXEC: i32 = 0o2_000_000;
    pub const AT_REMOVEDIR: i32 = 0x200;
    pub const ELOOP: i32 = 40;
    pub const AT_FDCWD: i32 = -100;
    #[repr(C)]
    pub struct Dirent {
        pub ino: u64,
        pub off: i64,
        pub reclen: u16,
        pub typ: u8,
        pub name: [std::ffi::c_char; 256],
    }
}

#[cfg(all(target_os = "linux", not(target_arch = "aarch64")))]
mod c {
    pub const O_NOFOLLOW: i32 = 0o400_000;
    pub const O_DIRECTORY: i32 = 0o200_000;
    pub const O_CLOEXEC: i32 = 0o2_000_000;
    pub const AT_REMOVEDIR: i32 = 0x200;
    pub const ELOOP: i32 = 40;
    pub const AT_FDCWD: i32 = -100;
    #[repr(C)]
    pub struct Dirent {
        pub ino: u64,
        pub off: i64,
        pub reclen: u16,
        pub typ: u8,
        pub name: [std::ffi::c_char; 256],
    }
}

const ENOTDIR: i32 = 20;
const EACCES: i32 = 13;
const EPERM: i32 = 1;

extern "C" {
    fn openat(dirfd: c_int, path: *const c_char, flags: c_int, ...) -> c_int;
    fn unlinkat(dirfd: c_int, path: *const c_char, flags: c_int) -> c_int;
    fn fdopendir(fd: c_int) -> *mut c_void;
    fn readdir(dir: *mut c_void) -> *mut c::Dirent;
    fn closedir(dir: *mut c_void) -> c_int;
    fn geteuid() -> u32;
}

/// What opening one name under a folder gave.
enum Opened {
    Dir(File),
    /// Not a folder (a file, or a link of any kind): it is removed as itself, never followed.
    NotDir,
}

/// Opens `name` under `parent` (the working folder when `parent` is `None`) as a folder, never through a link.
fn open_dir(parent: Option<&File>, name: &CStr) -> Result<Opened> {
    let flags = c::O_NOFOLLOW | c::O_DIRECTORY | c::O_CLOEXEC;
    // The flags leave out O_ACCMODE, which is O_RDONLY (0).
    let at = parent.map_or(c::AT_FDCWD, |p| p.as_raw_fd());
    // SAFETY: `name` is a NUL-terminated string that outlives the call, `at` is an open folder descriptor or AT_FDCWD,
    // and the flags are plain integers; the call reads no other memory.
    let fd = unsafe { openat(at, name.as_ptr(), flags) };
    if fd >= 0 {
        // SAFETY: `fd` was just returned by openat, is open, and nothing else owns it.
        return Ok(Opened::Dir(unsafe { File::from_raw_fd(fd) }));
    }
    let e = Error::last_os_error();
    match e.raw_os_error() {
        Some(ENOTDIR) | Some(c::ELOOP) => Ok(Opened::NotDir),
        _ => Err(e),
    }
}

/// Removes one entry of `dir`, a folder when `as_dir`.
fn unlink(dir: &File, name: &CStr, as_dir: bool) -> Result<()> {
    let flags = if as_dir { c::AT_REMOVEDIR } else { 0 };
    // SAFETY: `name` is a NUL-terminated string that outlives the call and `dir` is an open folder descriptor.
    let r = unsafe { unlinkat(dir.as_raw_fd(), name.as_ptr(), flags) };
    if r == 0 {
        Ok(())
    } else {
        Err(Error::last_os_error())
    }
}

/// As `unlink`; when it is refused for a folder the user owns, that folder gets `u+rwx` once and the call is tried again.
fn unlink_retry(dir: &File, name: &CStr, as_dir: bool) -> Result<()> {
    match unlink(dir, name, as_dir) {
        Err(e) if matches!(e.raw_os_error(), Some(EACCES) | Some(EPERM)) => {
            let meta = dir.metadata()?;
            // SAFETY: geteuid takes no arguments, reads no memory and cannot fail.
            if meta.uid() != unsafe { geteuid() } {
                return Err(e);
            }
            dir.set_permissions(std::fs::Permissions::from_mode(meta.mode() | 0o700))?;
            unlink(dir, name, as_dir)
        }
        other => other,
    }
}

/// The names in `dir`, without `.` and `..`.
fn names(dir: &File) -> Result<Vec<CString>> {
    let own = dir.try_clone()?;
    let fd = own.as_raw_fd();
    std::mem::forget(own); // fdopendir owns the copy now, closedir closes it.
                           // SAFETY: `fd` is an open folder descriptor that nothing else owns; on success the stream owns it.
    let stream = unsafe { fdopendir(fd) };
    if stream.is_null() {
        let e = Error::last_os_error();
        // SAFETY: fdopendir failed, so `fd` is still ours and open; wrap it so it closes.
        drop(unsafe { File::from_raw_fd(fd) });
        return Err(e);
    }
    let mut out = Vec::new();
    loop {
        // SAFETY: `stream` is the open stream from fdopendir.
        let ent = unsafe { readdir(stream) };
        if ent.is_null() {
            break;
        }
        // SAFETY: readdir returned a non-null entry whose `name` is NUL-terminated; it is copied before the next call.
        let name = unsafe { CStr::from_ptr((*ent).name.as_ptr()) };
        if name.to_bytes() != b"." && name.to_bytes() != b".." {
            out.push(name.to_owned());
        }
    }
    // SAFETY: `stream` is open and not used again.
    unsafe { closedir(stream) };
    Ok(out)
}

/// Removes the entries of the open folder `dir` (at `path`), then reports whether a folder was left in place.
fn empty_folder(
    dir: &File,
    path: &Path,
    root_dev: u64,
    other_device: &dyn Fn(&Path, u64, u64) -> bool,
    left: &mut bool,
) -> Result<()> {
    for name in names(dir)? {
        let child = path.join(std::ffi::OsStr::from_bytes(name.to_bytes()));
        match open_dir(Some(dir), &name)? {
            Opened::NotDir => unlink_retry(dir, &name, false)?,
            Opened::Dir(sub) => {
                let dev = sub.metadata()?.dev();
                if other_device(&child, dev, root_dev) {
                    *left = true;
                    continue;
                }
                let mut inner = false;
                empty_folder(&sub, &child, root_dev, other_device, &mut inner)?;
                if inner {
                    *left = true;
                } else {
                    unlink_retry(dir, &name, true)?;
                }
            }
        }
    }
    Ok(())
}

/// Removes `path` and what it holds. `other_device(path, device, root_device)` says a folder is to stay (a mount point): it stays, with its parents.
pub fn remove_tree_fd(path: &Path, other_device: &dyn Fn(&Path, u64, u64) -> bool) -> Result<()> {
    let cpath = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| Error::new(ErrorKind::InvalidInput, "a name with a NUL byte"))?;
    let Opened::Dir(root) = open_dir(None, &cpath)? else {
        return Err(Error::new(ErrorKind::InvalidInput, "not a folder"));
    };
    let root_dev = root.metadata()?.dev();
    let mut left = false;
    empty_folder(&root, path, root_dev, other_device, &mut left)?;
    if left {
        return Err(Error::other(
            "a folder on another device inside it was left in place",
        ));
    }
    // The root's own name is removed through its parent folder, opened the same way.
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let Some(base) = path.file_name() else {
        return Err(Error::new(ErrorKind::InvalidInput, "no folder name"));
    };
    let cparent = CString::new(parent.as_os_str().as_bytes())
        .map_err(|_| Error::new(ErrorKind::InvalidInput, "a name with a NUL byte"))?;
    let Opened::Dir(pdir) = open_dir(None, &cparent)? else {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "the parent is not a folder",
        ));
    };
    let cbase = CString::new(base.as_bytes())
        .map_err(|_| Error::new(ErrorKind::InvalidInput, "a name with a NUL byte"))?;
    unlink_retry(&pdir, &cbase, true)
}
