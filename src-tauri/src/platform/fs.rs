//! File system access (SI-10): private files for settings, history and state (SEC-02), watching
//! the settings file for edits (SET-02), and directory reads for completion and path highlighting
//! that never block typing (SCL-09).

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use serde::Serialize;

/// Replaces `path` with `bytes` atomically. The file is readable by the owner only, and so is
/// its directory when this creates it (SEC-02). A crash leaves the old file or the new one,
/// never a mix, and so do writers replacing the same file at once, in this process or another:
/// each writes a temporary file of its own (REL-03).
pub fn write_private_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path.parent().filter(|dir| !dir.as_os_str().is_empty());
    if let Some(dir) = dir {
        DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    sweep_temp_files(path);
    let tmp = temp_path(path);
    let written = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written?;
    // The rename lasts through a power cut once the directory is on disk too.
    if let Some(dir) = dir.and_then(|dir| File::open(dir).ok()) {
        // SAFETY: `dir` is an open descriptor for the duration of the call.
        unsafe { libc::fsync(dir.as_raw_fd()) };
    }
    Ok(())
}

/// A temporary file beside `path` that no other writer uses: `<name>.<pid>.<n>.tmp`.
fn temp_path(path: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(format!(".{}.{n}.tmp", std::process::id()));
    path.with_file_name(name)
}

/// Removes the temporary files for `path` that processes which have since gone left behind, as
/// when one was killed while writing.
fn sweep_temp_files(path: &Path) {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else {
        return;
    };
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(pid) = file_name
            .to_str()
            .and_then(|other| other.strip_prefix(name)?.strip_prefix('.'))
            .and_then(|rest| rest.strip_suffix(".tmp"))
            .and_then(|rest| rest.split_once('.'))
            .and_then(|(pid, n)| n.parse::<u64>().ok().and(pid.parse::<i32>().ok()))
        else {
            continue;
        };
        if pid != std::process::id() as i32 && !process_exists(pid) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn process_exists(pid: i32) -> bool {
    // SAFETY: signal 0 only checks whether the process exists.
    let found = unsafe { libc::kill(pid, 0) } == 0;
    found || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// What a file was when it was read or written: its device, inode, size and modification time.
/// Each atomic replacement makes a new inode, so another one shows as a different stamp.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    dev: u64,
    ino: u64,
    len: u64,
    mtime: (i64, i64),
}

impl Stamp {
    fn of(meta: &fs::Metadata) -> Self {
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
            len: meta.len(),
            mtime: (meta.mtime(), meta.mtime_nsec()),
        }
    }
}

/// The stamp of the file at `path` now, or `None` if there is none.
pub fn stamp(path: &Path) -> io::Result<Option<Stamp>> {
    match fs::metadata(path) {
        Ok(meta) => Ok(Some(Stamp::of(&meta))),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

/// The contents of the file at `path`, with the stamp of the very file they were read from.
pub fn read_stamped(path: &Path) -> io::Result<(Vec<u8>, Stamp)> {
    let mut file = File::open(path)?;
    let stamp = Stamp::of(&file.metadata()?);
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok((bytes, stamp))
}

/// An exclusive lock on a file, shared with other processes, released when dropped or when the
/// process ends however it ends.
pub struct FileLock(#[allow(dead_code)] File);

/// Takes the lock on `path`, a file only the owner can read, created if need be, waiting up to
/// `timeout` for another holder to let it go. `None` where the file system has no locks, as
/// some network ones don't.
pub fn lock_file(path: &Path, timeout: Duration) -> io::Result<Option<FileLock>> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)?;
    let deadline = Instant::now() + timeout;
    loop {
        // SAFETY: `file` is an open descriptor for the duration of the call.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(Some(FileLock(file)));
        }
        let err = io::Error::last_os_error();
        match err.raw_os_error() {
            Some(libc::EWOULDBLOCK) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Some(libc::EWOULDBLOCK) => return Err(io::ErrorKind::TimedOut.into()),
            // One code on Linux, two on macOS.
            Some(code) if code == libc::ENOTSUP || code == libc::EOPNOTSUPP => return Ok(None),
            Some(libc::EINTR) => {}
            _ => return Err(err),
        }
    }
}

/// Writes `bytes` to `path` in the background, unless a file is there by then: the file is the
/// owner's only, like [`write_private_atomic`]'s (SEC-02). For a new file whose first content
/// nothing waits for, so writing it delays nothing, and anything written there meanwhile wins.
pub fn create_private_in_background(path: PathBuf, bytes: &'static [u8]) {
    let create = move || -> io::Result<()> {
        if let Some(dir) = path.parent() {
            DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        }
        let mut file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => return Ok(()),
            opened => opened?,
        };
        file.write_all(bytes)
    };
    let started = std::thread::Builder::new()
        .name("create-file".into())
        .spawn(move || {
            if let Err(err) = create() {
                eprintln!("Couldn’t create a file: {err}");
            }
        });
    if let Err(err) = started {
        eprintln!("Couldn’t create a file: {err}");
    }
}

/// Takes away whatever others may do with `path`, a file or directory that should be the user's
/// alone (SEC-02): one an older version made, or the user, or an editor that saves a new file in
/// place of the old. The owner keeps their own permissions, so a file made read-only stays so.
/// Anything not there, or not the user's, is left as it is.
pub fn keep_private(path: &Path) {
    let Ok(meta) = fs::metadata(path) else { return };
    let mode = meta.permissions().mode();
    // SAFETY: getuid has no failure.
    if mode & 0o077 == 0 || meta.uid() != unsafe { libc::getuid() } {
        return;
    }
    if let Err(err) = fs::set_permissions(path, fs::Permissions::from_mode(mode & 0o700)) {
        eprintln!("Couldn’t make {} private: {err}", path.display());
    }
}

/// Writes `bytes` to `path` as `write_private_atomic` does, unless it already holds them, in
/// which case it is only kept private.
pub fn write_private_if_changed(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if fs::read(path).ok().as_deref() == Some(bytes) {
        keep_private(path);
        Ok(())
    } else {
        write_private_atomic(path, bytes)
    }
}

/// Makes the directory at `path` the user's alone (SEC-02).
pub fn make_private_dir(path: &Path) -> io::Result<()> {
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

/// The file at `path`, with when it was last written, where the file system says.
pub fn read_with_time(path: &Path) -> io::Result<(Vec<u8>, Option<SystemTime>)> {
    let bytes = fs::read(path)?;
    let written = fs::metadata(path).and_then(|meta| meta.modified()).ok();
    Ok((bytes, written))
}

/// Whether `path` is a directory, following links.
pub fn is_dir(path: &Path) -> bool {
    path.is_dir()
}

/// `path` with every link and `..` resolved, if it exists.
pub fn canonical(path: &Path) -> io::Result<PathBuf> {
    fs::canonicalize(path)
}

/// The bytes of the file at `path`.
pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    fs::read(path)
}

/// The text of the file at `path`.
pub fn read_to_string(path: &Path) -> io::Result<String> {
    fs::read_to_string(path)
}

/// The text of the file at `path`, if it is a file of at most `max` bytes.
pub fn read_small(path: &Path, max: u64) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > max {
        return None;
    }
    fs::read_to_string(path).ok()
}

/// When the file or directory at `path` was last changed, where the file system says.
pub fn modified(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|meta| meta.modified()).ok()
}

/// Whether anything is at `path`, following links. A path that can't be looked at isn't.
pub fn exists(path: &Path) -> bool {
    path.exists()
}

/// Whether `path` is a file, following links.
pub fn is_file(path: &Path) -> bool {
    path.is_file()
}

/// The names in the directory at `dir`.
pub fn names_in(dir: &Path) -> io::Result<Vec<std::ffi::OsString>> {
    Ok(fs::read_dir(dir)?
        .flatten()
        .map(|entry| entry.file_name())
        .collect())
}

/// Writes `bytes` to a new file at `path` that only the user can read (SEC-02). A file already
/// there is an error.
pub fn create_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)
}

/// Removes the file at `path`, if it is there.
pub fn remove_file(path: &Path) {
    let _ = fs::remove_file(path);
}

/// A new file name in the app's private temporary directory (`private_temp_dir`), with a random
/// part so no one can guess it, if the directory can be made.
pub fn private_temp_file(prefix: &str, extension: &str) -> Option<PathBuf> {
    let dir = private_temp_dir(&std::env::temp_dir()).ok()?;
    Some(dir.join(format!("{prefix}-{}.{extension}", super::random_token())))
}

/// The app's own directory for temporary files in `temp`, `twominal-<pid>`, readable by the user
/// only (SEC-02): for the command line ⌥E edits (SCL-63), and the programs bash runs at its
/// prompt. One already there that is a link, or someone else's, is refused, so what is written
/// in it can't end up where others read it.
pub fn private_temp_dir(temp: &Path) -> io::Result<PathBuf> {
    let dir = temp.join(format!("twominal-{}", std::process::id()));
    DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
    let meta = fs::symlink_metadata(&dir)?;
    // SAFETY: getuid has no failure.
    if !meta.is_dir() || meta.uid() != unsafe { libc::getuid() } {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} isn’t a folder of Twominal’s own.", dir.display()),
        ));
    }
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
    Ok(dir)
}

/// Runs `work` on its own thread and gives up waiting after `timeout`. A thread stuck on a slow
/// file system is left to finish on its own; while too many are stuck, lookups fail at once
/// rather than start more (SCL-09).
pub fn with_deadline<T: Send + 'static>(
    timeout: Duration,
    work: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    static LOOKUPS: Deadlines = Deadlines::new(8);
    LOOKUPS.run(timeout, work)
}

/// Runs work with time limits, keeping count of the threads still stuck past theirs.
struct Deadlines {
    stuck: AtomicUsize,
    max_stuck: usize,
}

const RUNNING: u8 = 0;
const DONE: u8 = 1;
const ABANDONED: u8 = 2;

impl Deadlines {
    const fn new(max_stuck: usize) -> Self {
        Self {
            stuck: AtomicUsize::new(0),
            max_stuck,
        }
    }

    fn run<T: Send + 'static>(
        &'static self,
        timeout: Duration,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Option<T> {
        if self.stuck.load(Ordering::SeqCst) >= self.max_stuck {
            return None;
        }
        /// Marks the work done when the thread ends, even by a panic, which ends it as surely
        /// (REL-02): a thread that is gone is no longer stuck.
        struct Finished(Arc<AtomicU8>, &'static Deadlines);
        impl Drop for Finished {
            fn drop(&mut self) {
                if self.0.swap(DONE, Ordering::SeqCst) == ABANDONED {
                    self.1.stuck.fetch_sub(1, Ordering::SeqCst);
                }
            }
        }

        let (tx, rx) = mpsc::sync_channel(1);
        let state = Arc::new(AtomicU8::new(RUNNING));
        let finished = Finished(state.clone(), self);
        std::thread::Builder::new()
            .name("fs-deadline".into())
            .spawn(move || {
                let _finished = finished;
                let _ = tx.send(work());
            })
            .ok()?;
        match rx.recv_timeout(timeout) {
            Ok(value) => Some(value),
            // The work panicked.
            Err(mpsc::RecvTimeoutError::Disconnected) => None,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // Counted first, so the thread finishing meanwhile never takes away more than
                // was added.
                self.stuck.fetch_add(1, Ordering::SeqCst);
                if state
                    .compare_exchange(RUNNING, ABANDONED, Ordering::SeqCst, Ordering::SeqCst)
                    .is_err()
                {
                    // It finished just now after all.
                    self.stuck.fetch_sub(1, Ordering::SeqCst);
                    return rx.try_recv().ok();
                }
                None
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Dir,
    File,
    /// Sockets, pipes, devices, and links that lead nowhere.
    Other,
}

/// One directory entry. Symbolic links report the kind of their target.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub name: String,
    pub kind: Kind,
    pub symlink: bool,
    pub executable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listing {
    /// Sorted by name.
    pub entries: Vec<Entry>,
    /// The directory has more entries than were read.
    pub truncated: bool,
}

/// Reads up to `max_entries` entries of `dir`, giving up after `timeout` with
/// [`io::ErrorKind::TimedOut`]. Names that are not valid UTF-8 are skipped, since they cannot be
/// typed on the command line.
pub fn list_dir(dir: PathBuf, max_entries: usize, timeout: Duration) -> io::Result<Listing> {
    with_deadline(timeout, move || list_dir_blocking(&dir, max_entries))
        .unwrap_or_else(|| Err(io::ErrorKind::TimedOut.into()))
}

/// Like [`list_dir`] with no time limit of its own, for work already running under one.
pub fn list_dir_blocking(dir: &Path, max_entries: usize) -> io::Result<Listing> {
    let mut entries = Vec::new();
    let mut truncated = false;
    for entry in fs::read_dir(dir)? {
        let Ok(entry) = entry else { continue };
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if entries.len() == max_entries {
            truncated = true;
            break;
        }
        let symlink = entry.file_type().is_ok_and(|kind| kind.is_symlink());
        let (kind, executable) = describe(&entry.path());
        entries.push(Entry {
            name,
            kind,
            symlink,
            executable,
        });
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Listing { entries, truncated })
}

/// Like [`list_dir`], but a listing read moments ago is used again while its directory is
/// unchanged, so completing or suggesting a path as each key is typed reads a large directory
/// once (PERF-04).
pub fn list_dir_cached(
    dir: PathBuf,
    max_entries: usize,
    timeout: Duration,
) -> io::Result<Arc<Listing>> {
    with_deadline(timeout, move || list_dir_cached_blocking(&dir, max_entries))
        .unwrap_or_else(|| Err(io::ErrorKind::TimedOut.into()))
}

/// Like [`list_dir_cached`] with no time limit of its own, for work already running under one.
pub fn list_dir_cached_blocking(dir: &Path, max_entries: usize) -> io::Result<Arc<Listing>> {
    LISTINGS.get(dir, max_entries)
}

/// Drops the listings read so far: a command has run, and may have changed what they list.
pub fn forget_listings() {
    LISTINGS.clear();
}

static LISTINGS: Listings = Listings::new();

/// How long a listing is used again at most.
const LISTING_MAX_AGE: Duration = Duration::from_secs(2);
/// Listings kept at most, the oldest dropped first.
const LISTINGS_KEPT: usize = 8;

/// Listings read moments ago. One is used again for [`LISTING_MAX_AGE`] while the directory's
/// modification time is unchanged, which it is not once an entry is added, removed or renamed.
/// An entry can change kind without that, as with `chmod +x`: the age limit bounds how long
/// another program's change goes unseen, and [`forget_listings`] drops them all once a command
/// has run.
struct Listings(Mutex<Vec<CachedListing>>);

struct CachedListing {
    dir: PathBuf,
    max_entries: usize,
    modified: SystemTime,
    read: Instant,
    listing: Arc<Listing>,
}

impl Listings {
    const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    fn kept(&self) -> std::sync::MutexGuard<'_, Vec<CachedListing>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn get(&self, dir: &Path, max_entries: usize) -> io::Result<Arc<Listing>> {
        let modified = fs::metadata(dir)?.modified()?;
        let fresh = |cached: &&CachedListing| {
            cached.dir == dir
                && cached.max_entries == max_entries
                && cached.modified == modified
                && cached.read.elapsed() < LISTING_MAX_AGE
        };
        if let Some(cached) = self.kept().iter().find(fresh) {
            return Ok(cached.listing.clone());
        }
        let read = Instant::now();
        let listing = Arc::new(list_dir_blocking(dir, max_entries)?);
        let mut kept = self.kept();
        kept.retain(|cached| cached.dir != dir || cached.max_entries != max_entries);
        if kept.len() >= LISTINGS_KEPT {
            kept.remove(0);
        }
        kept.push(CachedListing {
            dir: dir.to_owned(),
            max_entries,
            modified,
            read,
            listing: listing.clone(),
        });
        Ok(listing)
    }

    fn clear(&self) {
        self.kept().clear();
    }
}

/// What `path` is, following links, and whether it is an executable file, or `None` if it does
/// not exist. It has no time limit of its own: it is for work already running under one.
pub fn path_kind(path: &Path) -> Option<(Kind, bool)> {
    path.try_exists().unwrap_or(false).then(|| describe(path))
}

fn describe(path: &Path) -> (Kind, bool) {
    match fs::metadata(path) {
        Ok(meta) if meta.is_dir() => (Kind::Dir, false),
        Ok(meta) if meta.is_file() => (Kind::File, meta.permissions().mode() & 0o111 != 0),
        _ => (Kind::Other, false),
    }
}

/// Calls `on_change`, from a thread of its own, whenever the file at `path` may have changed:
/// written in place, replaced by an editor that saves through a new file, created or deleted
/// (SET-02). A burst of changes, as an editor makes while saving, comes as one call. A symbolic
/// link is followed to the file it names. The thread waits on the OS and does nothing until
/// something changes (PERF-08).
#[cfg(target_os = "macos")]
pub fn watch_file(path: PathBuf, on_change: impl Fn() + Send + 'static) -> io::Result<()> {
    use std::os::fd::RawFd;

    /// Opens `path` only to hear of changes to it.
    fn open_for_events(path: &Path) -> io::Result<RawFd> {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(path.as_os_str().as_bytes())
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        // SAFETY: the path is a valid C string for the duration of the call.
        let fd = unsafe { libc::open(path.as_ptr(), libc::O_EVTONLY | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(fd)
    }

    fn register(queue: RawFd, fd: RawFd, fflags: u32) -> io::Result<()> {
        let change = libc::kevent {
            ident: fd as usize,
            filter: libc::EVFILT_VNODE,
            flags: libc::EV_ADD | libc::EV_CLEAR,
            fflags,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        // SAFETY: one change in, no events out; both pointers are valid for the call.
        let result =
            unsafe { libc::kevent(queue, &change, 1, std::ptr::null_mut(), 0, std::ptr::null()) };
        if result < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Waits for events, for at most `limit` if one is given; how many came.
    fn wait(queue: RawFd, limit: Option<Duration>) -> isize {
        // SAFETY: `kevent` is plain data, for which all zeroes is a valid value.
        let mut events: [libc::kevent; 8] = unsafe { std::mem::zeroed() };
        let timeout = limit.map(|limit| libc::timespec {
            tv_sec: limit.as_secs() as libc::time_t,
            tv_nsec: limit.subsec_nanos() as libc::c_long,
        });
        let timeout_ptr = timeout
            .as_ref()
            .map_or(std::ptr::null(), |timeout| timeout as *const libc::timespec);
        // SAFETY: the event buffer and the timeout outlive the call.
        unsafe {
            libc::kevent(
                queue,
                std::ptr::null(),
                0,
                events.as_mut_ptr(),
                events.len() as libc::c_int,
                timeout_ptr,
            ) as isize
        }
    }

    /// Watches the file there now, if there is one; its descriptor, or -1.
    fn watch_path(queue: RawFd, path: &Path) -> RawFd {
        let Ok(fd) = open_for_events(path) else {
            return -1;
        };
        let changes = libc::NOTE_WRITE
            | libc::NOTE_EXTEND
            | libc::NOTE_ATTRIB
            | libc::NOTE_DELETE
            | libc::NOTE_RENAME;
        if register(queue, fd, changes).is_err() {
            // SAFETY: `fd` was opened above and is closed once.
            unsafe { libc::close(fd) };
            return -1;
        }
        fd
    }

    let dir = path
        .parent()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?
        .to_owned();
    // SAFETY: kqueue takes no arguments.
    let queue = unsafe { libc::kqueue() };
    if queue < 0 {
        return Err(io::Error::last_os_error());
    }
    // The directory tells when a file is saved by renaming another over it, or is created.
    let dir_watch = open_for_events(&dir).and_then(|fd| {
        register(
            queue,
            fd,
            libc::NOTE_WRITE | libc::NOTE_DELETE | libc::NOTE_RENAME,
        )
        .map(|()| fd)
    });
    if let Err(err) = dir_watch {
        // SAFETY: the queue was opened above and is closed once.
        unsafe { libc::close(queue) };
        return Err(err);
    }
    // Watched before returning, so no change made after it is missed.
    let mut file = watch_path(queue, &path);
    std::thread::Builder::new()
        .name("settings-watch".into())
        .spawn(move || {
            loop {
                if wait(queue, None) < 0 {
                    if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    break;
                }
                while wait(queue, Some(Duration::from_millis(50))) > 0 {}
                // The file may be another one now: watch whichever is there. Closing a
                // descriptor removes its events from the queue.
                if file >= 0 {
                    // SAFETY: `file` came from `watch_path` and is closed once.
                    unsafe { libc::close(file) };
                }
                file = watch_path(queue, &path);
                on_change();
            }
        })?;
    Ok(())
}

/// Files aren't watched on other platforms yet: changes to the settings file apply at the next
/// launch, or when made in the Settings window.
#[cfg(not(target_os = "macos"))]
pub fn watch_file(_path: PathBuf, _on_change: impl Fn() + Send + 'static) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    /// A fresh directory under the system temp directory, unique to this test.
    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("twominal-fs-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn a_listing_is_read_again_once_its_directory_changes() {
        let dir = temp_dir("cached");
        fs::write(dir.join("one"), b"").unwrap();
        let listings = Listings::new();
        let first = listings.get(&dir, 100).unwrap();
        assert!(Arc::ptr_eq(&first, &listings.get(&dir, 100).unwrap()));
        // A different limit reads its own.
        assert!(!Arc::ptr_eq(&first, &listings.get(&dir, 1).unwrap()));

        fs::write(dir.join("two"), b"").unwrap();
        let names = |listing: &Listing| -> Vec<String> {
            listing
                .entries
                .iter()
                .map(|entry| entry.name.clone())
                .collect()
        };
        assert_eq!(names(&listings.get(&dir, 100).unwrap()), ["one", "two"]);

        // A file made executable leaves its directory as it was, until the listings are dropped.
        let cached = listings.get(&dir, 100).unwrap();
        fs::set_permissions(dir.join("one"), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!listings.get(&dir, 100).unwrap().entries[0].executable);
        listings.clear();
        let read = listings.get(&dir, 100).unwrap();
        assert!(!Arc::ptr_eq(&cached, &read));
        assert!(read.entries[0].executable);
    }

    #[test]
    fn listings_kept_are_few() {
        let listings = Listings::new();
        let dirs: Vec<PathBuf> = (0..=LISTINGS_KEPT)
            .map(|n| temp_dir(&format!("kept-{n}")))
            .collect();
        let first = listings.get(&dirs[0], 10).unwrap();
        for dir in &dirs[1..] {
            listings.get(dir, 10).unwrap();
        }
        assert_eq!(listings.kept().len(), LISTINGS_KEPT);
        assert!(!Arc::ptr_eq(&first, &listings.get(&dirs[0], 10).unwrap()));
        assert!(listings.get(&dirs[0].join("missing"), 10).is_err());
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn private_files_are_owner_only_and_replaced_whole() {
        let dir = temp_dir("private").join("nested");
        let path = dir.join("settings.toml");
        write_private_atomic(&path, b"one").unwrap();
        write_private_atomic(&path, b"two").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two");
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(names(&dir), ["settings.toml"], "no temporary file is left");
    }

    #[test]
    fn files_others_could_read_are_made_private() {
        let dir = temp_dir("loose");
        let file = dir.join("settings.toml");
        fs::write(&file, b"").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        keep_private(&file);
        keep_private(&dir);
        assert_eq!((mode(&file), mode(&dir)), (0o600, 0o700), "SEC-02");

        // The owner's own permissions stay: a file made read-only stays read-only.
        let read_only = dir.join("read-only");
        fs::write(&read_only, b"").unwrap();
        fs::set_permissions(&read_only, fs::Permissions::from_mode(0o444)).unwrap();
        keep_private(&read_only);
        assert_eq!(mode(&read_only), 0o400);
        keep_private(&dir.join("missing"));
    }

    #[test]
    fn a_temp_folder_that_is_a_link_is_refused() {
        let temp = temp_dir("tmp");
        let elsewhere = temp_dir("tmp-elsewhere");
        let made = private_temp_dir(&temp).unwrap();
        assert_eq!(mode(&made), 0o700);
        fs::remove_dir(&made).unwrap();
        symlink(&elsewhere, &made).unwrap();
        assert!(private_temp_dir(&temp).is_err(), "SEC-02");
    }

    #[test]
    fn temp_files_of_processes_that_have_gone_are_swept() {
        let dir = temp_dir("leftover");
        let path = dir.join("history");
        // A process that has ended, whose number is free.
        let mut gone = std::process::Command::new("/usr/bin/true").spawn().unwrap();
        let gone_pid = gone.id();
        gone.wait().unwrap();
        let stale = dir.join(format!("history.{gone_pid}.3.tmp"));
        fs::write(&stale, b"stale").unwrap();
        // One of a process that runs, which may yet rename it, stays.
        let running = dir.join("history.1.0.tmp");
        fs::write(&running, b"busy").unwrap();
        write_private_atomic(&path, b"fresh").unwrap();
        assert_eq!(mode(&path), 0o600);
        assert!(!stale.exists());
        assert!(running.exists());
        assert_eq!(names(&dir), ["history", "history.1.0.tmp"]);
    }

    #[test]
    fn writers_at_once_leave_one_whole_version() {
        let dir = temp_dir("racing");
        let path = dir.join("history.jsonl");
        // Large enough that a write takes several system calls.
        let version = |writer: usize, n: usize| -> Vec<u8> {
            let line = format!("writer {writer} save {n}\n");
            line.repeat(20_000 / line.len()).into_bytes()
        };
        write_private_atomic(&path, &version(9, 0)).unwrap();
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let reader = {
            let (path, done) = (path.clone(), done.clone());
            std::thread::spawn(move || {
                let mut reads = 0;
                while !done.load(Ordering::SeqCst) {
                    let bytes = fs::read(&path).unwrap();
                    let first = bytes.split(|&b| b == b'\n').next().unwrap().to_vec();
                    let mut line = first.clone();
                    line.push(b'\n');
                    assert_eq!(bytes, line.repeat(bytes.len() / line.len()), "a mix");
                    assert!(!first.is_empty());
                    reads += 1;
                }
                reads
            })
        };
        let writers: Vec<_> = (0..6)
            .map(|writer| {
                let path = path.clone();
                std::thread::spawn(move || {
                    for n in 0..30 {
                        write_private_atomic(&path, &version(writer, n)).unwrap();
                    }
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }
        done.store(true, Ordering::SeqCst);
        assert!(reader.join().unwrap() > 0);
        assert_eq!(names(&dir), ["history.jsonl"]);
    }

    #[test]
    fn a_file_lock_is_exclusive_and_goes_with_its_holder() {
        let dir = temp_dir("lock");
        let path = dir.join("history.jsonl.lock");
        let held = lock_file(&path, Duration::from_secs(1)).unwrap().unwrap();
        assert_eq!(mode(&path), 0o600);
        let err = lock_file(&path, Duration::from_millis(30)).err().unwrap();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        drop(held);
        assert!(lock_file(&path, Duration::from_millis(30))
            .unwrap()
            .is_some());
    }

    #[test]
    fn stamps_tell_another_version_of_a_file() {
        let dir = temp_dir("stamp");
        let path = dir.join("history.jsonl");
        assert_eq!(stamp(&path).unwrap(), None);
        write_private_atomic(&path, b"one\n").unwrap();
        let (bytes, read) = read_stamped(&path).unwrap();
        assert_eq!(bytes, b"one\n");
        assert_eq!(stamp(&path).unwrap(), Some(read));
        // The same size, written again: a new file all the same.
        write_private_atomic(&path, b"two\n").unwrap();
        assert_ne!(stamp(&path).unwrap(), Some(read));
    }

    #[test]
    fn listing_reports_kinds_links_and_executables() {
        let dir = temp_dir("list");
        fs::create_dir(dir.join("src")).unwrap();
        fs::write(dir.join("notes.txt"), b"").unwrap();
        fs::write(dir.join("run.sh"), b"").unwrap();
        fs::set_permissions(dir.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
        symlink(dir.join("src"), dir.join("link")).unwrap();
        symlink(dir.join("missing"), dir.join("dangling")).unwrap();

        let listing = list_dir(dir, 100, Duration::from_secs(5)).unwrap();
        assert!(!listing.truncated);
        let entry = |name, kind, symlink, executable| Entry {
            name: String::from(name),
            kind,
            symlink,
            executable,
        };
        assert_eq!(
            listing.entries,
            [
                entry("dangling", Kind::Other, true, false),
                entry("link", Kind::Dir, true, false),
                entry("notes.txt", Kind::File, false, false),
                entry("run.sh", Kind::File, false, true),
                entry("src", Kind::Dir, false, false),
            ]
        );
    }

    #[test]
    fn listing_stops_at_the_limit() {
        let dir = temp_dir("limit");
        for n in 0..5 {
            fs::write(dir.join(format!("f{n}")), b"").unwrap();
        }
        let listing = list_dir(dir, 3, Duration::from_secs(5)).unwrap();
        assert_eq!(listing.entries.len(), 3);
        assert!(listing.truncated);
    }

    #[test]
    fn missing_directories_are_errors() {
        let err = list_dir(temp_dir("gone").join("nope"), 10, Duration::from_secs(5)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn path_kinds() {
        let dir = temp_dir("kinds");
        fs::write(dir.join("file"), b"").unwrap();
        fs::write(dir.join("tool"), b"").unwrap();
        fs::set_permissions(dir.join("tool"), fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(path_kind(&dir), Some((Kind::Dir, false)));
        assert_eq!(path_kind(&dir.join("file")), Some((Kind::File, false)));
        assert_eq!(path_kind(&dir.join("tool")), Some((Kind::File, true)));
        assert_eq!(path_kind(&dir.join("nope")), None);
    }

    #[test]
    fn stuck_lookups_stop_new_ones_until_they_finish() {
        static LIMITED: Deadlines = Deadlines::new(2);
        let (release, wait) = mpsc::channel::<()>();
        let wait = Arc::new(std::sync::Mutex::new(wait));
        let stuck = || {
            let wait = wait.clone();
            move || {
                let _ = wait.lock().unwrap().recv();
            }
        };
        let short = Duration::from_millis(20);
        assert_eq!(LIMITED.run(short, stuck()), None);
        assert_eq!(LIMITED.run(short, stuck()), None);
        assert_eq!(
            LIMITED.run(Duration::from_secs(5), || 1),
            None,
            "too many are stuck: it fails at once"
        );
        // The stuck ones finish; lookups run again.
        release.send(()).unwrap();
        release.send(()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while LIMITED.stuck.load(Ordering::SeqCst) > 0 {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(LIMITED.run(Duration::from_secs(5), || 2), Some(2));
    }

    #[test]
    fn work_that_panics_fails_without_counting_as_stuck() {
        static LIMITED: Deadlines = Deadlines::new(1);
        for _ in 0..3 {
            let failed = LIMITED.run(Duration::from_secs(5), || -> u8 { panic!("a bug") });
            assert_eq!(failed, None);
        }
        assert_eq!(LIMITED.run(Duration::from_secs(5), || 3), Some(3));
    }

    #[test]
    fn slow_work_times_out() {
        let slow = with_deadline(Duration::from_millis(20), || {
            std::thread::sleep(Duration::from_secs(2));
            1
        });
        assert_eq!(slow, None);
        assert_eq!(with_deadline(Duration::from_secs(5), || 2), Some(2));
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn a_watched_file_reports_each_way_it_changes() {
        let dir = std::env::temp_dir().join(format!("twominal-watch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.toml");
        fs::write(&path, "a = 1\n").unwrap();
        let (tx, rx) = mpsc::channel();
        watch_file(path.clone(), move || {
            let _ = tx.send(());
        })
        .unwrap();
        let changed = |what: &str| {
            rx.recv_timeout(Duration::from_secs(5))
                .unwrap_or_else(|_| panic!("no change heard after {what}"));
            while rx.recv_timeout(Duration::from_millis(200)).is_ok() {}
        };

        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"b = 2\n")
            .unwrap();
        changed("a write in place");
        write_private_atomic(&path, b"c = 3\n").unwrap();
        changed("a new file renamed over it");
        fs::remove_file(&path).unwrap();
        changed("deleting it");
        fs::write(&path, "d = 4\n").unwrap();
        changed("creating it again");
        fs::write(&path, "e = 5\n").unwrap();
        changed("writing the file created again");
    }
}
