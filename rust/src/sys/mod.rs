//! Shared measuring helpers for the trial programs: CPU and memory read from the kernel.

pub mod apisock;
#[cfg(target_os = "macos")]
pub mod fsevents;
pub mod mmap;
#[cfg(target_os = "macos")]
pub mod procfiles;
#[cfg(target_os = "macos")]
pub mod spacemalloc;
pub mod sqlite;

/// The bytes free for a user on the volume that holds `path` (`bavail` times the block size, as `diskSpace` of
/// `src/platform/darwin.mjs` reads it); `None` when the volume cannot be read.
pub fn free_bytes_of(path: &str) -> Option<u64> {
    volume_of(path).map(|(free, _)| free)
}

/// The machine's host name (`os.hostname()` of Node), or `None` when it cannot be read.
pub fn hostname() -> Option<String> {
    extern "C" {
        fn gethostname(name: *mut u8, len: usize) -> i32;
    }
    let mut buf = [0u8; 256];
    // SAFETY: the buffer is live for its length, and `gethostname` writes no more than that.
    let rc = unsafe { gethostname(buf.as_mut_ptr(), buf.len()) };
    if rc != 0 {
        return None;
    }
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    Some(String::from_utf8_lossy(&buf[..end]).into_owned())
}

/// The user temp folder macOS names, whatever `TMPDIR` says (`userTempDir` of `src/platform/darwin.mjs`); `None` when
/// it cannot be read.
pub fn user_temp_dir() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        extern "C" {
            fn confstr(name: i32, buf: *mut u8, len: usize) -> usize;
        }
        const CS_DARWIN_USER_TEMP_DIR: i32 = 65537;
        let mut buf = [0u8; 1024];
        // SAFETY: the buffer is live for its length, and `confstr` writes no more than that.
        let n = unsafe { confstr(CS_DARWIN_USER_TEMP_DIR, buf.as_mut_ptr(), buf.len()) };
        if n < 2 || n > buf.len() {
            return None;
        }
        Some(
            String::from_utf8_lossy(&buf[..n - 1])
                .trim_end_matches('/')
                .to_string(),
        )
    }
    #[cfg(not(target_os = "macos"))]
    Some(std::env::temp_dir().to_string_lossy().into_owned())
}

/// The data volume has less than 30 percent free (`diskLowPct` of the Node engine); `false` when it cannot be read.
pub fn disk_is_low() -> bool {
    volume_of(DATA_VOLUME).is_some_and(|(free, total)| free < total / 10 * 3)
}

const DATA_VOLUME: &str = if cfg!(target_os = "macos") {
    "/System/Volumes/Data"
} else {
    "/"
};

/// The free bytes and the size of the volume that holds `path`; `None` when it cannot be read.
pub fn volume_of(path: &str) -> Option<(u64, u64)> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        /// The head of `struct statfs`: macOS (64-bit) puts the block size first, Linux the type; the rest is padding.
        #[repr(C)]
        struct Statfs {
            #[cfg(target_os = "macos")]
            f_bsize: u32,
            #[cfg(target_os = "macos")]
            f_iosize: i32,
            #[cfg(target_os = "linux")]
            f_type: i64,
            #[cfg(target_os = "linux")]
            f_bsize: i64,
            f_blocks: u64,
            f_bfree: u64,
            f_bavail: u64,
            rest: [u8; 4096],
        }
        // macOS writes 2168 bytes; a smaller buffer lets the kernel overwrite the stack.
        const _: () = assert!(std::mem::size_of::<Statfs>() >= 2168);
        extern "C" {
            fn statfs(path: *const std::ffi::c_char, buf: *mut Statfs) -> i32;
        }
        let c = cstring(path.as_bytes()).ok()?;
        let mut buf = std::mem::MaybeUninit::<Statfs>::zeroed();
        // SAFETY: c is a valid NUL-terminated string; buf is larger than the kernel's struct, so the call fills a part of it.
        let rc = unsafe { statfs(c.as_ptr(), buf.as_mut_ptr()) };
        if rc != 0 {
            return None;
        }
        // SAFETY: the buffer was zeroed and the call succeeded, so every field holds a value.
        let b = unsafe { buf.assume_init() };
        let _ = (b.f_blocks, b.f_bfree, &b.rest);
        (b.f_blocks > 0).then(|| {
            let size = b.f_bsize as u64;
            (
                b.f_bavail.saturating_mul(size),
                b.f_blocks.saturating_mul(size),
            )
        })
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = path;
        None
    }
}

/// The free share (0 to 1) of the data volume; `None` when it cannot be read.
pub fn free_share() -> Option<f64> {
    volume_of(DATA_VOLUME).map(|(free, total)| free as f64 / total as f64)
}

/// The free bytes of the data volume (`/System/Volumes/Data` on a Mac, `/` elsewhere).
pub fn free_bytes() -> Option<u64> {
    free_bytes_of(DATA_VOLUME)
}

/// Removes the plain file at `path` through a handle of its folder, never following a link: only while the file opened
/// there belongs to `uid` and `still` says it is the one judged.
pub fn remove_judged_file(
    path: &std::path::Path,
    uid: u32,
    still: &dyn Fn(&std::fs::Metadata) -> bool,
) -> std::io::Result<()> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::fs::MetadataExt;
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
    };
    let parent = cstring(parent.as_os_str().as_encoded_bytes())?;
    let name = cstring(name.as_encoded_bytes())?;
    let open = |at: i32, name: &std::ffi::CStr, flags: i32| {
        // SAFETY: `at` is AT_FDCWD or an open folder handle and `name` a NUL-terminated string that outlives the call.
        let fd = unsafe { openat(at, name.as_ptr(), flags) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: fd is a new descriptor this function owns.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    };
    let dir = open(AT_FDCWD, &parent, O_RDONLY | O_DIRECTORY | O_CLOEXEC)?;
    // O_NONBLOCK: a pipe swapped in at the name must not hold the open.
    let file = std::fs::File::from(open(
        dir.as_raw_fd(),
        &name,
        O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC,
    )?);
    let m = file.metadata()?;
    if !m.is_file() || m.uid() != uid || !still(&m) {
        return Err(std::io::Error::other(
            "it changed since it was judged, or is another user's",
        ));
    }
    // SAFETY: dir is an open folder handle and name a valid NUL-terminated string; unlinkat never follows a final link.
    if unsafe { unlinkat(dir.as_raw_fd(), name.as_ptr(), 0) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// The user id this process acts as.
pub fn effective_uid() -> u32 {
    // SAFETY: `geteuid` takes no argument, reads no memory and cannot fail.
    unsafe { geteuid() }
}

/// Removes the folder `path` and what it holds, but never walks into a folder on another device (a mount point).
/// A folder that `other_device` names stays in place, with its parent. Errors when something was left that way.
/// The walk goes by open folder handles, never by path, so a subfolder swapped for a link during the walk is removed
/// as a link and its target stays. A folder the user owns that denies the removal gets u+rwx once and one retry.
pub fn remove_tree(path: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let root = path.symlink_metadata()?.dev();
    remove_tree_with(path, &|_, dev| dev != root)
}

/// As `remove_tree`, and `each_folder` runs just before each subfolder is opened (the caller renews its lease there).
pub fn remove_tree_each(
    path: &std::path::Path,
    each_folder: &mut dyn FnMut(&std::path::Path),
) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let root = path.symlink_metadata()?.dev();
    remove_tree_hooked(path, &|_, dev| dev != root, each_folder)
}

/// As `remove_tree`, with the device test given (a test's own): it gets the folder's path and its device number.
pub fn remove_tree_with(
    path: &std::path::Path,
    other_device: &dyn Fn(&std::path::Path, u64) -> bool,
) -> std::io::Result<()> {
    remove_tree_hooked(path, other_device, &mut |_| {})
}

/// As `remove_tree_with`; `before_open` runs just before each subfolder is opened (a test swaps it there).
fn remove_tree_hooked(
    path: &std::path::Path,
    other_device: &dyn Fn(&std::path::Path, u64) -> bool,
    before_open: &mut dyn FnMut(&std::path::Path),
) -> std::io::Result<()> {
    use std::os::fd::{FromRawFd, OwnedFd};
    let c = cstring(path.as_os_str().as_encoded_bytes())?;
    // SAFETY: c is a valid NUL-terminated string that outlives the call; the flags are plain integers.
    let fd = unsafe {
        openat(
            AT_FDCWD,
            c.as_ptr(),
            O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: fd is a fresh descriptor that nothing else owns.
    let dir = unsafe { OwnedFd::from_raw_fd(fd) };
    let mut left = false;
    walk_remove(&dir, path, other_device, before_open, &mut left)?;
    drop(dir);
    if left {
        return Err(std::io::Error::other(
            "a folder on another device inside it was left in place",
        ));
    }
    std::fs::remove_dir(path)
}

fn cstring(b: &[u8]) -> std::io::Result<std::ffi::CString> {
    std::ffi::CString::new(b).map_err(|_| std::io::Error::other("a name holds a NUL byte"))
}

#[cfg(target_os = "macos")]
mod fl {
    pub const O_DIRECTORY: i32 = 0x10_0000;
    pub const O_NOFOLLOW: i32 = 0x100;
    pub const O_CLOEXEC: i32 = 0x100_0000;
    pub const O_NONBLOCK: i32 = 0x4;
    pub const AT_FDCWD: i32 = -2;
    pub const AT_REMOVEDIR: i32 = 0x80;
    pub const NAME_OFFSET: usize = 21;
}
#[cfg(all(not(target_os = "macos"), target_arch = "aarch64"))]
mod fl {
    pub const O_DIRECTORY: i32 = 0x4000;
    pub const O_NOFOLLOW: i32 = 0x8000;
    pub const O_CLOEXEC: i32 = 0x8_0000;
    pub const O_NONBLOCK: i32 = 0x800;
    pub const AT_FDCWD: i32 = -100;
    pub const AT_REMOVEDIR: i32 = 0x200;
    pub const NAME_OFFSET: usize = 19;
}
#[cfg(all(not(target_os = "macos"), not(target_arch = "aarch64")))]
mod fl {
    pub const O_DIRECTORY: i32 = 0x1_0000;
    pub const O_NOFOLLOW: i32 = 0x2_0000;
    pub const O_CLOEXEC: i32 = 0x8_0000;
    pub const O_NONBLOCK: i32 = 0x800;
    pub const AT_FDCWD: i32 = -100;
    pub const AT_REMOVEDIR: i32 = 0x200;
    pub const NAME_OFFSET: usize = 19;
}
use fl::{AT_FDCWD, AT_REMOVEDIR, NAME_OFFSET, O_CLOEXEC, O_DIRECTORY, O_NOFOLLOW, O_NONBLOCK};
const O_RDONLY: i32 = 0;

extern "C" {
    fn openat(dirfd: i32, path: *const std::ffi::c_char, flags: i32, ...) -> i32;
    fn unlinkat(dirfd: i32, path: *const std::ffi::c_char, flags: i32) -> i32;
    fn dup(fd: i32) -> i32;
    fn fdopendir(fd: i32) -> *mut std::ffi::c_void;
    fn readdir(dir: *mut std::ffi::c_void) -> *const u8;
    fn closedir(dir: *mut std::ffi::c_void) -> i32;
    fn geteuid() -> u32;
}

/// The names in the open folder `dir` (not "." or ".."), read from a copy of its handle.
fn list_names(dir: &std::os::fd::OwnedFd) -> std::io::Result<Vec<std::ffi::CString>> {
    use std::os::fd::AsRawFd;
    // SAFETY: dup takes a valid open descriptor and returns a new one or -1.
    let copy = unsafe { dup(dir.as_raw_fd()) };
    if copy < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: copy is a valid directory descriptor; fdopendir takes it over (closedir closes it).
    let stream = unsafe { fdopendir(copy) };
    if stream.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    let mut names = Vec::new();
    loop {
        // SAFETY: stream is the open stream above; a non-null result points at a dirent that stays valid until the next call.
        let ent = unsafe { readdir(stream) };
        if ent.is_null() {
            break;
        }
        // SAFETY: d_name sits at NAME_OFFSET in struct dirent on this target and is NUL-terminated inside the entry.
        let name = unsafe { std::ffi::CStr::from_ptr(ent.add(NAME_OFFSET).cast()) };
        let b = name.to_bytes();
        if b != b"." && b != b".." {
            names.push(name.to_owned());
        }
    }
    // SAFETY: stream is open and closed once.
    unsafe { closedir(stream) };
    Ok(names)
}

fn unlink_in(dir: &std::os::fd::OwnedFd, name: &std::ffi::CStr, flags: i32) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: dir is an open folder handle and name a valid NUL-terminated string; unlinkat never follows a final link.
    if unsafe { unlinkat(dir.as_raw_fd(), name.as_ptr(), flags) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Runs `op`; when it is refused for a folder the user owns, sets u+rwx on that folder through its handle and runs `op` once more.
fn retry_after_chmod(
    dir: &std::os::fd::OwnedFd,
    mut op: impl FnMut() -> std::io::Result<()>,
) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    match op() {
        Err(e) if e.raw_os_error() == Some(13) => {
            // SAFETY: the descriptor is borrowed for this call only; ManuallyDrop keeps File from closing it.
            let f = std::mem::ManuallyDrop::new(unsafe {
                <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(dir.as_raw_fd())
            });
            let m = f.metadata()?;
            // SAFETY: geteuid takes no arguments and cannot fail.
            if m.uid() != unsafe { geteuid() } {
                return Err(e);
            }
            f.set_permissions(std::fs::Permissions::from_mode((m.mode() & 0o7777) | 0o700))?;
            op()
        }
        r => r,
    }
}

fn walk_remove(
    dir: &std::os::fd::OwnedFd,
    path: &std::path::Path,
    other_device: &dyn Fn(&std::path::Path, u64) -> bool,
    before_open: &mut dyn FnMut(&std::path::Path),
    left: &mut bool,
) -> std::io::Result<()> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    for name in list_names(dir)? {
        let p = path.join(std::ffi::OsStr::from_bytes(name.to_bytes()));
        // A file or a link goes at once; a folder refuses a plain unlink, and is entered.
        match retry_after_chmod(dir, || unlink_in(dir, &name, 0)) {
            Ok(()) => continue,
            Err(e) if is_dir_refusal(&e) => {}
            Err(e) => return Err(e),
        }
        before_open(&p);
        // SAFETY: dir is an open folder handle, name a valid string; O_NOFOLLOW refuses a link, O_DIRECTORY a non-folder.
        let fd = unsafe {
            openat(
                dir.as_raw_fd(),
                name.as_ptr(),
                O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC,
            )
        };
        if fd < 0 {
            let e = std::io::Error::last_os_error();
            // Swapped for a link or a file after the check: remove what is there, never its target.
            if is_swap_refusal(&e) {
                retry_after_chmod(dir, || unlink_in(dir, &name, 0))?;
                continue;
            }
            return Err(e);
        }
        // SAFETY: fd is a fresh descriptor that nothing else owns.
        let sub = unsafe { OwnedFd::from_raw_fd(fd) };
        let dev = {
            let f =
                std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(sub.as_raw_fd()) });
            f.metadata()?.dev()
        };
        if other_device(&p, dev) {
            *left = true;
            continue;
        }
        let mut inner = false;
        walk_remove(&sub, &p, other_device, before_open, &mut inner)?;
        drop(sub);
        if inner {
            *left = true;
        } else {
            retry_after_chmod(dir, || unlink_in(dir, &name, AT_REMOVEDIR))?;
        }
    }
    Ok(())
}

/// A plain unlink of a folder fails with EPERM on macOS and EISDIR on Linux.
fn is_dir_refusal(e: &std::io::Error) -> bool {
    matches!(e.raw_os_error(), Some(1) | Some(21))
}

/// ELOOP (a link) or ENOTDIR (a file) from an open that asked for a folder without following links.
fn is_swap_refusal(e: &std::io::Error) -> bool {
    matches!(e.raw_os_error(), Some(20) | Some(40) | Some(62))
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Timeval {
    sec: i64,
    usec: i32,
}

#[repr(C)]
#[derive(Default)]
struct Rusage {
    utime: Timeval,
    stime: Timeval,
    maxrss: i64,
    rest: [i64; 13],
}

#[repr(C)]
#[derive(Default)]
struct Timespec {
    sec: i64,
    nsec: i64,
}

#[cfg(target_os = "macos")]
const CLOCK_THREAD_CPUTIME_ID: i32 = 16;
#[cfg(not(target_os = "macos"))]
const CLOCK_THREAD_CPUTIME_ID: i32 = 3;

extern "C" {
    fn getrusage(who: i32, usage: *mut Rusage) -> i32;
    fn clock_gettime(clock: i32, ts: *mut Timespec) -> i32;
}

/// CPU time used by the calling thread so far, in milliseconds. A test that shares the process with others reads this.
pub fn thread_cpu_ms() -> f64 {
    let mut t = Timespec::default();
    // SAFETY: Timespec matches struct timespec on 64-bit macOS and Linux.
    unsafe { clock_gettime(CLOCK_THREAD_CPUTIME_ID, &mut t) };
    t.sec as f64 * 1000.0 + t.nsec as f64 / 1e6
}

/// CPU time used by this process so far, in milliseconds (user plus system).
pub fn cpu_ms() -> f64 {
    let mut u = Rusage::default();
    // SAFETY: Rusage matches the macOS struct rusage layout; 0 is RUSAGE_SELF.
    unsafe { getrusage(0, &mut u) };
    let t = |v: Timeval| v.sec as f64 * 1000.0 + v.usec as f64 / 1000.0;
    t(u.utime) + t(u.stime)
}

/// Peak resident memory of this process so far, in bytes (macOS reports bytes).
pub fn peak_rss_bytes() -> i64 {
    let mut u = Rusage::default();
    // SAFETY: as above.
    unsafe { getrusage(0, &mut u) };
    u.maxrss
}

#[cfg(target_os = "macos")]
extern "C" {
    fn malloc_zone_pressure_relief(zone: *mut std::os::raw::c_void, goal: usize) -> usize;
}

/// Gives the pages the allocator holds free back to the system (a null zone is every zone, a goal of 0 is all of them).
/// A look that read many small folders leaves megabytes of free blocks that still count in the footprint. Returns the
/// bytes given back; 0 where the call does not exist.
pub fn give_back_memory() -> usize {
    #[cfg(target_os = "macos")]
    {
        // SAFETY: a null zone means all zones and a goal of 0 means no limit; the call reads and writes no memory of ours.
        unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) }
    }
    #[cfg(not(target_os = "macos"))]
    {
        0
    }
}

extern "C" {
    fn flock(fd: i32, operation: i32) -> i32;
}

const LOCK_EX: i32 = 2;
const LOCK_NB: i32 = 4;

/// Takes an exclusive lock on an open file without waiting. True when taken, false when another holder has it.
/// The kernel drops the lock when the process ends, so a crash never leaves a stale lock.
pub fn try_lock_exclusive(fd: i32) -> bool {
    // SAFETY: `flock` takes a file descriptor the caller owns and two flags; it reads no memory.
    unsafe { flock(fd, LOCK_EX | LOCK_NB) == 0 }
}

extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
    fn setpriority(which: i32, who: u32, prio: i32) -> i32;
}

/// What a signal call came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sent {
    Sent,
    /// No such process (`ESRCH`): it ended before the call reached it.
    Gone,
    /// Any other refusal, with its `errno`.
    Refused(i32),
}

/// Sends signal `sig` to `pid`. The act module is the only caller; it checks the process is the one judged first.
pub fn send_signal(pid: i32, sig: i32) -> Sent {
    // SAFETY: `kill` takes two integers and reads no memory.
    if unsafe { kill(pid, sig) } == 0 {
        return Sent::Sent;
    }
    match std::io::Error::last_os_error().raw_os_error() {
        Some(3) => Sent::Gone,
        other => Sent::Refused(other.unwrap_or(0)),
    }
}

/// True while `pid` is a process this user may signal or one that exists but is another user's (signal 0 sends nothing).
pub fn signal_alive(pid: i32) -> bool {
    // SAFETY: as `send_signal`; signal 0 only checks.
    unsafe { kill(pid, 0) == 0 || std::io::Error::last_os_error().raw_os_error() == Some(1) }
}

/// The priority of a process. `Background` is what `taskpolicy -b` sets, `Lowest` what `renice -n 20` sets, `Normal` what `taskpolicy -B` sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Priority {
    Background,
    Lowest,
    Normal,
}

/// Sets the priority of `pid`. `Sent::Gone` when it ended first.
pub fn set_priority(pid: i32, how: Priority) -> Sent {
    // PRIO_PROCESS is 0 and PRIO_DARWIN_PROCESS is 4; PRIO_DARWIN_BG is 0x1000 (sys/resource.h).
    let (which, prio) = match how {
        Priority::Background => (4, 0x1000),
        Priority::Normal => (4, 0),
        Priority::Lowest => (0, 20),
    };
    // SAFETY: `setpriority` takes three integers and reads no memory.
    if unsafe { setpriority(which, pid as u32, prio) } == 0 {
        return Sent::Sent;
    }
    match std::io::Error::last_os_error().raw_os_error() {
        Some(3) => Sent::Gone,
        other => Sent::Refused(other.unwrap_or(0)),
    }
}

// ── readings: memory pressure, CPU ticks and processes, read from the kernel with no program started ──

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::{
    boot_ms, cpu_ticks, for_each_fd, for_each_socket, pid_args, pid_cpu_footprint, pid_path,
    pressure_level, proc_table, total_memory_bytes, FdKind,
};

/// When the machine started, in ms since the epoch, or `None`.
#[cfg(not(target_os = "macos"))]
pub fn boot_ms() -> Option<i64> {
    None
}

/// The kernel's memory pressure level (1 normal, 2 warn, 4 critical), or `None` when it cannot be read.
#[cfg(not(target_os = "macos"))]
pub fn pressure_level() -> Option<i32> {
    None
}

/// `(idle, total)` CPU ticks of the whole machine, or `None`.
#[cfg(not(target_os = "macos"))]
pub fn cpu_ticks() -> Option<(u64, u64)> {
    None
}

/// The raw process table, one entry for each process of every owner.
#[cfg(not(target_os = "macos"))]
pub fn proc_table() -> Option<Vec<u8>> {
    None
}

/// `(cpu_ms, footprint_kb)` of one process, or `None` (the process is another user's or gone).
#[cfg(not(target_os = "macos"))]
pub fn pid_cpu_footprint(_pid: i32) -> Option<(u64, u64)> {
    None
}

/// The program path of one process, or `None`.
#[cfg(not(target_os = "macos"))]
pub fn pid_path(_pid: i32) -> Option<String> {
    None
}

/// Calls `each` with the raw socket record of every socket one process holds open; none off the Mac.
#[cfg(not(target_os = "macos"))]
pub fn for_each_socket(_pid: i32, _each: &mut dyn FnMut(&[u8])) {}

/// What one open descriptor is: a socket or a pipe.
#[cfg(not(target_os = "macos"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FdKind {
    Socket,
    Pipe,
}

/// Calls `each` with the raw record of every socket and pipe of one process; false off the Mac (unreadable).
#[cfg(not(target_os = "macos"))]
pub fn for_each_fd(_pid: i32, _each: &mut dyn FnMut(FdKind, &[u8])) -> bool {
    false
}

/// The Mac's memory in bytes; `None` off the Mac.
#[cfg(not(target_os = "macos"))]
pub fn total_memory_bytes() -> Option<u64> {
    None
}

/// The raw arguments and environment of one process; none off the Mac.
#[cfg(not(target_os = "macos"))]
pub fn pid_args(_pid: i32) -> Option<Vec<u8>> {
    None
}

/// The names of the folders directly under `path`, read with `getattrlistbulk` on a Mac (many entries for each call,
/// 8 KB buffer, no per-entry stat) and with `read_dir` on any other system. A link is no folder. `None` when the
/// folder cannot be opened.
pub fn list_subfolders(path: &std::path::Path) -> Option<Vec<String>> {
    let names = list_subfolders_packed(path)?;
    Some((0..names.len()).map(|i| names.get(i).to_string()).collect())
}

/// As `list_subfolders`, kept in one packed list (in the order read) so a folder of 30,000 names holds no `String` for
/// each.
pub fn list_subfolders_packed(path: &std::path::Path) -> Option<crate::packed::Packed> {
    collect_subfolders(|each| each_entry(path, false, each))
}

/// Collects the folder names `read` hands over. `None` when `read` reports a failed read: a short list is never
/// handed back as a whole folder.
fn collect_subfolders(
    read: impl FnOnce(&mut dyn FnMut(&[u8], bool, u32)) -> bool,
) -> Option<crate::packed::Packed> {
    let mut out = crate::packed::Packed::default();
    let ok = read(&mut |name, is_dir, _| {
        if is_dir {
            out.push(&String::from_utf8_lossy(name));
        }
    });
    ok.then_some(out)
}

/// Reads the entries directly under `path` with their file flags, and hands each to `each` as (name bytes, is a
/// folder, flags). A Mac reads many entries for each call with `getattrlistbulk` and no per-entry stat; any other
/// system reads the folder and the file type of each entry (flags 0, as no flag is read there). `flags` false
/// skips the flags (the callback gets 0), which the kernel reads more cheaply. A link is no folder. `false`
/// when the folder cannot be opened, an entry cannot be read, or a record lacks its flags: the caller keeps.
pub fn each_entry(
    path: &std::path::Path,
    flags: bool,
    each: &mut dyn FnMut(&[u8], bool, u32),
) -> bool {
    #[cfg(target_os = "macos")]
    {
        bulk::each_entry(path, flags, each)
    }
    #[cfg(not(target_os = "macos"))]
    {
        use std::os::unix::ffi::OsStrExt;
        let _ = flags;
        let Ok(rd) = std::fs::read_dir(path) else {
            return false;
        };
        for e in rd {
            let Ok(e) = e else {
                return false;
            };
            let Ok(t) = e.file_type() else {
                return false;
            };
            each(e.file_name().as_bytes(), t.is_dir(), 0);
        }
        true
    }
}

#[cfg(target_os = "macos")]
mod bulk {
    use std::ffi::{c_char, c_int, c_void};
    use std::os::unix::ffi::OsStrExt;

    #[repr(C)]
    struct AttrList {
        bitmapcount: u16,
        reserved: u16,
        commonattr: u32,
        volattr: u32,
        dirattr: u32,
        fileattr: u32,
        forkattr: u32,
    }

    extern "C" {
        fn open(path: *const c_char, flags: c_int, ...) -> c_int;
        fn close(fd: c_int) -> c_int;
        fn getattrlistbulk(
            dirfd: c_int,
            alist: *mut AttrList,
            buf: *mut c_void,
            size: usize,
            options: u64,
        ) -> c_int;
    }

    const O_RDONLY: c_int = 0;
    const O_DIRECTORY: c_int = 0x0010_0000;
    const O_CLOEXEC: c_int = 0x0100_0000;
    const ATTR_BIT_MAP_COUNT: u16 = 5;
    const ATTR_CMN_NAME: u32 = 0x1;
    const ATTR_CMN_OBJTYPE: u32 = 0x8;
    const ATTR_CMN_FLAGS: u32 = 0x4_0000;
    const ATTR_CMN_RETURNED_ATTRS: u32 = 0x8000_0000;
    const VDIR: u32 = 2;
    /// Record start: 4 bytes of length, then the 20 bytes of the returned attribute set.
    const NAME_REF_AT: usize = 24;
    /// After the name reference (8 bytes) comes the object type.
    const OBJTYPE_AT: usize = 32;
    /// The flags follow the object type; the returned set's common bits are at byte 4 of the record.
    const FLAGS_AT: usize = 36;
    const RETURNED_COMMON_AT: usize = 4;

    /// Each entry of the folder with its object type and file flags. `false` on any read error or a record that
    /// does not carry the flags.
    pub fn each_entry(
        path: &std::path::Path,
        flags: bool,
        each: &mut dyn FnMut(&[u8], bool, u32),
    ) -> bool {
        let want = if flags { ATTR_CMN_FLAGS } else { 0 };
        let mut c = path.as_os_str().as_bytes().to_vec();
        c.push(0);
        // SAFETY: `c` is NUL-ended and lives for the call.
        let fd = unsafe { open(c.as_ptr().cast(), O_RDONLY | O_DIRECTORY | O_CLOEXEC) };
        if fd < 0 {
            return false;
        }
        let mut al = AttrList {
            bitmapcount: ATTR_BIT_MAP_COUNT,
            reserved: 0,
            commonattr: ATTR_CMN_RETURNED_ATTRS | ATTR_CMN_NAME | ATTR_CMN_OBJTYPE | want,
            volattr: 0,
            dirattr: 0,
            fileattr: 0,
            forkattr: 0,
        };
        let mut buf = [0u64; 1024]; // 8 KB
        let mut ok = true;
        'read: loop {
            // SAFETY: `al` and `buf` are live; the size passed is the buffer's size in bytes.
            let n = unsafe {
                getattrlistbulk(
                    fd,
                    &mut al,
                    buf.as_mut_ptr().cast(),
                    std::mem::size_of_val(&buf),
                    0,
                )
            };
            if n < 0 {
                ok = false;
                break;
            }
            if n == 0 {
                break;
            }
            // SAFETY: the buffer is live and holds `size_of_val` bytes; the kernel filled `n` records in it.
            let bytes = unsafe {
                std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), std::mem::size_of_val(&buf))
            };
            let mut p = 0usize;
            for _ in 0..n {
                let rd = |at: usize| {
                    bytes
                        .get(p + at..p + at + 4)
                        .and_then(|s| <[u8; 4]>::try_from(s).ok())
                        .map_or(0, u32::from_ne_bytes)
                };
                let len = rd(0) as usize;
                let rec_end = p + len;
                let name_at = p + NAME_REF_AT + rd(NAME_REF_AT) as i32 as usize;
                if len < OBJTYPE_AT + 4 + if flags { 4 } else { 0 }
                    || rec_end > bytes.len()
                    || rd(RETURNED_COMMON_AT) & want != want
                    || name_at >= rec_end
                {
                    ok = false;
                    break 'read;
                }
                let end = bytes[name_at..rec_end]
                    .iter()
                    .position(|&b| b == 0)
                    .map_or(rec_end, |z| name_at + z);
                each(
                    &bytes[name_at..end],
                    rd(OBJTYPE_AT) == VDIR,
                    if flags { rd(FLAGS_AT) } else { 0 },
                );
                p += len;
            }
        }
        // SAFETY: `fd` was opened above and is closed once.
        unsafe { close(fd) };
        ok
    }
}
#[cfg(target_os = "macos")]
extern "C" {
    fn proc_pidinfo(
        pid: i32,
        flavor: i32,
        arg: u64,
        buffer: *mut std::ffi::c_void,
        size: i32,
    ) -> i32;
    fn proc_pidfdinfo(
        pid: i32,
        fd: i32,
        flavor: i32,
        buffer: *mut std::ffi::c_void,
        size: i32,
    ) -> i32;
    fn sysctl(
        name: *mut i32,
        namelen: u32,
        oldp: *mut std::ffi::c_void,
        oldlenp: *mut usize,
        newp: *mut std::ffi::c_void,
        newlen: usize,
    ) -> i32;
    fn getuid() -> u32;
    fn getppid() -> i32;
    fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut std::ffi::c_void) -> i32;
    fn proc_reset_footprint_interval(pid: i32) -> i32;
    fn getpid() -> i32;
    fn proc_listpids(kind: u32, info: u32, buffer: *mut std::ffi::c_void, size: i32) -> i32;
}

#[cfg(target_os = "macos")]
const PROC_PIDLISTFDS: i32 = 1;
#[cfg(target_os = "macos")]
const PROC_PIDFDSOCKETINFO: i32 = 3;

/// The raw descriptor list of a process (`proc_pidinfo`, `PROC_PIDLISTFDS`). `None` when the kernel refuses.
#[cfg(target_os = "macos")]
pub fn fd_list(pid: i32) -> Option<Vec<u8>> {
    // SAFETY: a null buffer asks only for the byte count; no memory is written.
    let need = unsafe { proc_pidinfo(pid, PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
    if need <= 0 {
        return None;
    }
    let mut buf = vec![0u8; need as usize + 64 * 8];
    // SAFETY: `buf` is live and its length in bytes is passed as the size.
    let got = unsafe {
        proc_pidinfo(
            pid,
            PROC_PIDLISTFDS,
            0,
            buf.as_mut_ptr().cast(),
            buf.len() as i32,
        )
    };
    if got <= 0 {
        return None;
    }
    buf.truncate(got as usize);
    Some(buf)
}

/// The raw `socket_fdinfo` of one descriptor (`proc_pidfdinfo`, `PROC_PIDFDSOCKETINFO`).
#[cfg(target_os = "macos")]
pub fn socket_fdinfo(pid: i32, fd: i32) -> Option<Vec<u8>> {
    let mut buf = vec![0u8; 1024];
    // SAFETY: `buf` is live and its length in bytes is passed as the size.
    let got = unsafe {
        proc_pidfdinfo(
            pid,
            fd,
            PROC_PIDFDSOCKETINFO,
            buf.as_mut_ptr().cast(),
            buf.len() as i32,
        )
    };
    if got <= 0 {
        return None;
    }
    buf.truncate(got as usize);
    Some(buf)
}

/// The raw arguments block of a process (`sysctl kern.procargs2`).
#[cfg(target_os = "macos")]
pub fn procargs(pid: i32) -> Option<Vec<u8>> {
    let mut mib = [1i32, 49, pid]; // CTL_KERN, KERN_PROCARGS2, pid
    let mut len: usize = 0;
    // SAFETY: `mib` has 3 entries as passed; a null buffer asks only for the size.
    let rc = unsafe {
        sysctl(
            mib.as_mut_ptr(),
            3,
            std::ptr::null_mut(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 || len == 0 {
        return None;
    }
    let mut buf = vec![0u8; len];
    // SAFETY: `buf` is live with `len` bytes, and `len` is its size.
    let rc = unsafe {
        sysctl(
            mib.as_mut_ptr(),
            3,
            buf.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        return None;
    }
    buf.truncate(len);
    Some(buf)
}

#[cfg(not(target_os = "macos"))]
pub fn fd_list(_pid: i32) -> Option<Vec<u8>> {
    None
}
#[cfg(not(target_os = "macos"))]
pub fn socket_fdinfo(_pid: i32, _fd: i32) -> Option<Vec<u8>> {
    None
}
#[cfg(not(target_os = "macos"))]
pub fn procargs(_pid: i32) -> Option<Vec<u8>> {
    None
}

/// The raw `KERN_PROCARGS2` answer for `pid` (argument count, executable path, then the arguments and the
/// environment), as the kernel filled it. `None` when the process cannot be read (it ended, or belongs to another
/// user), and always on another system.
pub fn kern_procargs(pid: i32) -> Option<Vec<u8>> {
    let mut buf = Vec::new();
    kern_procargs_into(pid, &mut buf).then_some(buf)
}

/// As `kern_procargs`, into `buf`, which is cleared and grown to the answer. A caller that reads many processes keeps
/// one buffer, so the heap does not take a fresh block (and keep it) for each process.
#[cfg(target_os = "macos")]
pub fn kern_procargs_into(pid: i32, buf: &mut Vec<u8>) -> bool {
    let mut mib = [1, 49, pid]; // CTL_KERN, KERN_PROCARGS2, pid
    let mut len = 0usize;
    // SAFETY: `mib` has three entries; a null buffer asks only for the size, written to `len`.
    let rc = unsafe {
        sysctl(
            mib.as_mut_ptr(),
            3,
            std::ptr::null_mut(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 || len == 0 {
        return false;
    }
    buf.clear();
    buf.resize(len, 0);
    // SAFETY: `buf` is `len` bytes and live; the kernel writes at most `len` and sets `len` to what it wrote.
    let rc = unsafe {
        sysctl(
            mib.as_mut_ptr(),
            3,
            buf.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        return false;
    }
    buf.truncate(len);
    true
}

#[cfg(not(target_os = "macos"))]
pub fn kern_procargs_into(_pid: i32, _buf: &mut Vec<u8>) -> bool {
    false
}

/// The raw `kinfo_proc` table of every process of every owner (`sysctl KERN_PROC_ALL`), one call to size it and one to
/// fill it. `None` when the kernel refuses, and always on another system.
#[cfg(target_os = "macos")]
pub fn kern_proc_all() -> Option<Vec<u8>> {
    let mut mib = [1, 14, 0]; // CTL_KERN, KERN_PROC, KERN_PROC_ALL
    for _ in 0..3 {
        let mut len = 0usize;
        // SAFETY: `mib` has three entries; a null buffer asks only for the size, written to `len`.
        let rc = unsafe {
            sysctl(
                mib.as_mut_ptr(),
                3,
                std::ptr::null_mut(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc != 0 {
            return None;
        }
        len += len / 8 + 4096; // processes may start between the two calls
        let mut buf = vec![0u8; len];
        // SAFETY: `buf` is `len` bytes and live; the kernel writes at most `len` and sets `len` to what it wrote.
        let rc = unsafe {
            sysctl(
                mib.as_mut_ptr(),
                3,
                buf.as_mut_ptr().cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc == 0 {
            buf.truncate(len);
            return Some(buf);
        }
    }
    None
}

#[cfg(not(target_os = "macos"))]
pub fn kern_proc_all() -> Option<Vec<u8>> {
    None
}

/// True when no process has this pid any more (`proc_pidinfo` answers `ESRCH`, error 3). A process that exists but is not
/// ours answers another error, so it is not gone. Always false off the Mac.
#[cfg(target_os = "macos")]
pub fn process_gone(pid: i32) -> bool {
    const ESRCH: i32 = 3;
    const PROC_PIDTBSDINFO: i32 = 3;
    // A null buffer answers `ENOMEM` for an ended process on a real Mac, so the call needs a buffer to reach the
    // pid lookup that answers `ESRCH`. `proc_bsdinfo` is 136 bytes; 256 holds it.
    let mut buf = [0u8; 256];
    // SAFETY: `buf` is live and the size given is its length.
    let r = unsafe { proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, buf.as_mut_ptr().cast(), 256) };
    r <= 0 && std::io::Error::last_os_error().raw_os_error() == Some(ESRCH)
}

#[cfg(not(target_os = "macos"))]
pub fn process_gone(_pid: i32) -> bool {
    false
}

/// Gives `each` the raw `kinfo_proc` record of every process of every owner, one at a time (`sysctl KERN_PROC_PID` for
/// each id `proc_pids` lists), so no table of the whole list is held: the list is 648 bytes a process, about 0.4 MB for
/// 600 processes, and the loop's footprint is measured at its highest. A process that ended between the two calls is
/// skipped. `false` when the ids cannot be listed, and always on another system.
#[cfg(target_os = "macos")]
pub fn each_kern_proc(each: &mut dyn FnMut(&[u8; 648])) -> bool {
    let Some(pids) = proc_pids() else {
        return false;
    };
    let mut rec = [0u8; 648];
    for pid in pids {
        let mut mib = [1, 14, 1, pid]; // CTL_KERN, KERN_PROC, KERN_PROC_PID, pid
        let mut len = rec.len();
        // SAFETY: `mib` has four entries; `rec` is live and `len` bytes, and the kernel writes at most that many.
        let rc = unsafe {
            sysctl(
                mib.as_mut_ptr(),
                4,
                rec.as_mut_ptr().cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc == 0 && len == rec.len() {
            each(&rec);
        }
    }
    true
}

#[cfg(not(target_os = "macos"))]
pub fn each_kern_proc(_each: &mut dyn FnMut(&[u8; 648])) -> bool {
    false
}

/// The process id of the parent of this process (0 on another system).
#[cfg(target_os = "macos")]
pub fn parent_pid() -> i64 {
    // SAFETY: `getppid` takes no argument, reads no memory and cannot fail.
    i64::from(unsafe { getppid() })
}

#[cfg(not(target_os = "macos"))]
pub fn parent_pid() -> i64 {
    0
}

/// The user id of this process.
#[cfg(target_os = "macos")]
pub fn current_uid() -> u32 {
    // SAFETY: `getuid` takes no argument, reads no memory and cannot fail.
    unsafe { getuid() }
}

#[cfg(not(target_os = "macos"))]
pub fn current_uid() -> u32 {
    u32::MAX
}

/// Physical footprint of this process now and at its highest, in bytes, read with `proc_pid_rusage` as
/// `docs/rust.md` ("How to measure") says. `None` when it cannot be read, and always on another system.
#[cfg(target_os = "macos")]
pub fn footprint_bytes() -> Option<(u64, u64)> {
    // `rusage_info_v4` is a 16-byte uuid then 8-byte fields: `ri_phys_footprint` is field 7 and
    // `ri_lifetime_max_phys_footprint` field 28 after the uuid. The buffer is larger than the 296-byte struct.
    const RUSAGE_INFO_V4: i32 = 4;
    let mut buf = [0u64; 64];
    // SAFETY: `buf` is live, 8-byte aligned and 512 bytes, more than the struct the kernel fills for flavor 4.
    let rc = unsafe { proc_pid_rusage(getpid(), RUSAGE_INFO_V4, buf.as_mut_ptr().cast()) };
    (rc == 0).then(|| (buf[2 + 7], buf[2 + 28]))
}

/// Starts a new footprint interval: the highest footprint `interval_peak_bytes` gives is then the highest since this call.
#[cfg(target_os = "macos")]
pub fn reset_footprint_interval() {
    // SAFETY: the call takes only the process id and writes nothing of ours.
    unsafe { proc_reset_footprint_interval(getpid()) };
}

#[cfg(not(target_os = "macos"))]
pub fn reset_footprint_interval() {}

/// The highest physical footprint of this process since the last `reset_footprint_interval` (`ri_interval_max_phys_footprint`,
/// field 33 of `rusage_info_v4` after the uuid). `None` when it cannot be read, and always on another system.
#[cfg(target_os = "macos")]
pub fn interval_peak_bytes() -> Option<u64> {
    const RUSAGE_INFO_V4: i32 = 4;
    let mut buf = [0u64; 64];
    // SAFETY: `buf` is live, 8-byte aligned and 512 bytes, more than the struct the kernel fills for flavor 4.
    let rc = unsafe { proc_pid_rusage(getpid(), RUSAGE_INFO_V4, buf.as_mut_ptr().cast()) };
    (rc == 0).then(|| buf[2 + 33].max(buf[2 + 7]))
}

#[cfg(not(target_os = "macos"))]
pub fn interval_peak_bytes() -> Option<u64> {
    None
}

#[cfg(not(target_os = "macos"))]
pub fn footprint_bytes() -> Option<(u64, u64)> {
    None
}

/// What the file event stream has named since the last call; empty on a system with no stream.
pub fn take_dirty() -> crate::events::Dirty {
    stream::take(0)
}

/// What the stream over the transcript history has named since the last call; empty on a system with no stream.
pub fn take_history_dirty() -> crate::events::Dirty {
    stream::take(1)
}

/// Starts a second event stream over the transcript history folder, with its own queue. As `start_events`.
pub fn start_history_events(dir: &str) -> bool {
    stream::start(1, &[dir.to_string()], &[])
}

/// Starts the file event stream (FSEvents, folder level, one second of coalescing) over `roots`. The system runs the
/// callback on its own dispatch queue; this process adds no thread. False when it cannot start, and always on
/// another system. Started once; a second call does nothing and gives true.
pub fn start_events(roots: &[String]) -> bool {
    stream::start(0, roots, &[])
}

/// As `start_events`, and the streams of `file_roots` (each also one of `roots`) name every transcript file written,
/// made or removed (`Dirty::files`), so a reader of those files size-checks only the ones named.
pub fn start_events_with_files(roots: &[String], file_roots: &[String]) -> bool {
    stream::start(0, roots, file_roots)
}

#[cfg(target_os = "macos")]
mod stream {
    use super::fsevents::{Stream, SINCE_NOW};
    use crate::events::{Dirty, Queue};
    use std::sync::{Mutex, OnceLock};

    /// Queue 0 is the walk roots', queue 1 the transcript history's.
    static QUEUES: [Mutex<Option<Queue>>; 2] = [Mutex::new(None), Mutex::new(None)];
    static STARTED: [OnceLock<bool>; 2] = [OnceLock::new(), OnceLock::new()];
    /// The running streams, one for each root; they live for the whole process.
    static STREAMS: Mutex<Vec<Stream>> = Mutex::new(Vec::new());

    const LATENCY_SECONDS: f64 = 1.0;

    pub fn take(which: usize) -> Dirty {
        QUEUES[which]
            .lock()
            .ok()
            .and_then(|mut q| q.as_mut().map(Queue::take))
            .unwrap_or_default()
    }

    pub fn start(which: usize, roots: &[String], file_roots: &[String]) -> bool {
        *STARTED[which].get_or_init(|| {
            let streams: Vec<Stream> = roots
                .iter()
                .filter_map(|r| {
                    Stream::start(
                        r,
                        SINCE_NOW,
                        LATENCY_SECONDS,
                        file_roots.contains(r),
                        Box::new(move |events| {
                            if let Ok(mut q) = QUEUES[which].lock() {
                                let q = q.get_or_insert_with(Queue::from_env);
                                for e in events {
                                    q.push(e.path, e.flags);
                                }
                            }
                        }),
                    )
                })
                .collect();
            let any = !streams.is_empty();
            if let Ok(mut all) = STREAMS.lock() {
                all.extend(streams);
            }
            any
        })
    }
}

#[cfg(not(target_os = "macos"))]
mod stream {
    pub fn take(_which: usize) -> crate::events::Dirty {
        crate::events::Dirty::default()
    }
    pub fn start(_which: usize, _roots: &[String], _file_roots: &[String]) -> bool {
        false
    }
}

/// The ids of every process the caller may list (`proc_listpids`, all). `None` when it cannot be read, and always on
/// another system.
#[cfg(target_os = "macos")]
pub fn proc_pids() -> Option<Vec<i32>> {
    // SAFETY: a null buffer asks only for the size in bytes.
    let need = unsafe { proc_listpids(1, 0, std::ptr::null_mut(), 0) };
    if need <= 0 {
        return None;
    }
    let mut buf = vec![0i32; need as usize / 4 + 64];
    // SAFETY: `buf` is live and the size given is its size in bytes.
    let got = unsafe { proc_listpids(1, 0, buf.as_mut_ptr().cast(), (buf.len() * 4) as i32) };
    if got <= 0 {
        return None;
    }
    buf.truncate(got as usize / 4);
    buf.retain(|p| *p > 0);
    Some(buf)
}

#[cfg(not(target_os = "macos"))]
pub fn proc_pids() -> Option<Vec<i32>> {
    None
}

/// True when the process ids can be listed: the one size call of `proc_pids`, with no list built and no process read.
/// Always false on another system.
#[cfg(target_os = "macos")]
pub fn proc_list_readable() -> bool {
    // SAFETY: a null buffer asks only for the size in bytes.
    unsafe { proc_listpids(1, 0, std::ptr::null_mut(), 0) > 0 }
}

#[cfg(not(target_os = "macos"))]
pub fn proc_list_readable() -> bool {
    false
}

/// One `proc_pidinfo` answer (`flavor`, `arg`) for `pid`, as the bytes the kernel filled: `size` is the buffer size
/// to give, and a flavor that lists (file descriptors) gets `size` 0 first to learn the size. `None` when the process
/// cannot be read (it ended, or belongs to another user), and always on another system.
#[cfg(target_os = "macos")]
pub fn proc_info(pid: i32, flavor: i32, arg: u64, size: usize) -> Option<Vec<u8>> {
    let size = if size == 0 {
        // SAFETY: a null buffer asks only for the size in bytes.
        let need = unsafe { proc_pidinfo(pid, flavor, arg, std::ptr::null_mut(), 0) };
        if need <= 0 {
            return None;
        }
        need as usize + 8 * 16
    } else {
        size
    };
    let mut buf = vec![0u8; size];
    // SAFETY: `buf` is live and the size given is its length.
    let got = unsafe { proc_pidinfo(pid, flavor, arg, buf.as_mut_ptr().cast(), size as i32) };
    if got <= 0 {
        return None;
    }
    buf.truncate(got as usize);
    Some(buf)
}

#[cfg(not(target_os = "macos"))]
pub fn proc_info(_pid: i32, _flavor: i32, _arg: u64, _size: usize) -> Option<Vec<u8>> {
    None
}

/// The vnode path information of one open file (`proc_pidfdinfo`, flavor 2) as the bytes the kernel filled.
#[cfg(target_os = "macos")]
pub fn proc_fd_path_info(pid: i32, fd: i32, size: usize) -> Option<Vec<u8>> {
    let mut buf = vec![0u8; size];
    // SAFETY: `buf` is live and the size given is its length.
    let got = unsafe { proc_pidfdinfo(pid, fd, 2, buf.as_mut_ptr().cast(), size as i32) };
    if got <= 0 {
        return None;
    }
    buf.truncate(got as usize);
    Some(buf)
}

#[cfg(not(target_os = "macos"))]
pub fn proc_fd_path_info(_pid: i32, _fd: i32, _size: usize) -> Option<Vec<u8>> {
    None
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #[test]
    fn the_boot_time_is_in_the_past_and_not_after_the_first_process_started() {
        let boot = super::boot_ms().expect("kern.boottime");
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        assert!(
            boot > 946_684_800_000 && boot < now,
            "boot {boot} now {now}"
        );
        let table = super::kern_proc_all().expect("process list");
        let first = table
            .as_chunks::<648>()
            .0
            .iter()
            .filter(|e| u32::from_ne_bytes([e[40], e[41], e[42], e[43]]) == 1)
            .map(|e| i64::from_ne_bytes(e[0..8].try_into().unwrap()) * 1000)
            .next()
            .expect("pid 1");
        // Some macOS builds report a placeholder start (the year 1976) for pid 1: only a real start is compared.
        if first > 946_684_800_000 {
            assert!(boot / 1000 <= first / 1000 + 1, "boot {boot} pid 1 {first}");
        }
    }

    #[test]
    fn each_kern_proc_gives_the_record_of_each_process_with_no_table() {
        let me = std::process::id() as i32;
        let (mut seen, mut mine, mut pid1) = (0usize, false, false);
        assert!(super::each_kern_proc(&mut |rec| {
            let pid = i32::from_ne_bytes([rec[40], rec[41], rec[42], rec[43]]);
            seen += 1;
            mine |= pid == me;
            pid1 |= pid == 1;
        }));
        let table = super::kern_proc_all().expect("process list");
        let whole = table.len() / 648;
        // The two reads are not one instant: a few processes may start or end between them.
        assert!(seen.abs_diff(whole) <= 20, "{seen} against {whole}");
        assert!(mine && pid1, "own pid {mine}, pid 1 {pid1}");
    }

    #[test]
    fn one_buffer_serves_each_process_arguments_read() {
        let me = std::process::id() as i32;
        let mut buf = Vec::new();
        assert!(super::kern_procargs_into(me, &mut buf));
        let first = buf.clone();
        let (ptr, cap) = (buf.as_ptr(), buf.capacity());
        assert_eq!(super::kern_procargs(me).as_deref(), Some(first.as_slice()));
        assert!(super::kern_procargs_into(me, &mut buf));
        assert_eq!((buf.as_ptr(), buf.capacity()), (ptr, cap));
        assert_eq!(buf, first);
        assert!(!super::kern_procargs_into(i32::MAX, &mut buf));
    }
}

#[cfg(test)]
mod subfolder_tests {
    use super::collect_subfolders;

    #[test]
    fn a_failed_read_gives_none_not_a_short_list() {
        let got = collect_subfolders(|each| {
            each(b"a", true, 0);
            each(b"b", true, 0);
            false
        });
        assert!(got.is_none());
    }

    #[test]
    fn a_whole_read_keeps_folders_only() {
        let got = collect_subfolders(|each| {
            each(b"a", true, 0);
            each(b"f", false, 0);
            true
        })
        .unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got.get(0), "a");
    }
}

#[cfg(all(test, unix))]
mod remove_tests {
    use std::os::unix::fs::{symlink, PermissionsExt};

    fn scratch(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("sj-rm-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_tree_holding_a_read_only_folder_is_removed() {
        let d = scratch("ro");
        let top = d.join("judged");
        std::fs::create_dir_all(top.join("a/b")).unwrap();
        std::fs::write(top.join("a/f"), "x").unwrap();
        std::fs::write(top.join("a/b/g"), "y").unwrap();
        std::fs::set_permissions(top.join("a/b"), std::fs::Permissions::from_mode(0o555)).unwrap();
        std::fs::set_permissions(top.join("a"), std::fs::Permissions::from_mode(0o555)).unwrap();
        super::remove_tree(&top).unwrap();
        assert!(!top.exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_subfolder_swapped_for_a_link_leaves_the_link_target_alone() {
        let d = scratch("swap");
        let top = d.join("judged");
        let outside = d.join("outside");
        std::fs::create_dir_all(top.join("sub")).unwrap();
        std::fs::write(top.join("sub/f"), "x").unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep"), "y").unwrap();
        let mut swapped = false;
        super::remove_tree_hooked(&top, &|_, _| false, &mut |p| {
            if p.ends_with("sub") {
                std::fs::remove_dir_all(p).unwrap();
                symlink(&outside, p).unwrap();
                swapped = true;
            }
        })
        .unwrap();
        assert!(swapped);
        assert!(outside.join("keep").exists());
        assert!(!top.exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_link_to_a_folder_is_removed_as_a_link() {
        let d = scratch("link");
        let top = d.join("judged");
        let outside = d.join("outside");
        std::fs::create_dir_all(&top).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep"), "y").unwrap();
        symlink(&outside, top.join("l")).unwrap();
        super::remove_tree(&top).unwrap();
        assert!(outside.join("keep").exists());
        assert!(!top.exists());
        std::fs::remove_dir_all(&d).unwrap();
    }
}

/// Where `needle` first sits in `hay` (`memmem`); `needle` is not empty.
pub fn find_bytes(hay: &[u8], needle: &[u8]) -> Option<usize> {
    extern "C" {
        fn memmem(h: *const u8, hl: usize, n: *const u8, nl: usize) -> *const u8;
    }
    // SAFETY: both pointers are live for their lengths; the answer is null or points into `hay`.
    let at = unsafe { memmem(hay.as_ptr(), hay.len(), needle.as_ptr(), needle.len()) };
    (!at.is_null()).then(|| at as usize - hay.as_ptr() as usize)
}

#[cfg(test)]
mod temp_and_find_tests {
    use super::{find_bytes, user_temp_dir};

    #[test]
    fn the_user_temp_folder_is_a_real_folder() {
        let t = user_temp_dir().expect("a temp folder");
        assert!(std::path::Path::new(&t).is_dir(), "{t}");
    }

    #[test]
    fn bytes_are_found_where_they_first_sit() {
        assert_eq!(find_bytes(b"one two two", b"two"), Some(4));
        assert_eq!(find_bytes(b"one", b"two"), None);
    }
}

static STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

extern "C" fn note_stop(_sig: i32) {
    STOP.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Makes SIGINT and SIGTERM set a flag (`stop_asked`) in place of ending the process.
pub fn stop_on_signals() {
    extern "C" {
        fn signal(sig: i32, handler: extern "C" fn(i32)) -> usize;
    }
    // SAFETY: the handler only stores into an atomic, which is safe in a signal handler.
    unsafe {
        signal(2, note_stop);
        signal(15, note_stop);
    }
}

/// Whether a stop signal came since `stop_on_signals`.
pub fn stop_asked() -> bool {
    STOP.load(std::sync::atomic::Ordering::Relaxed)
}
