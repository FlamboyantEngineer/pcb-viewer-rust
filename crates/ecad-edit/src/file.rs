//! Files on disk: a changed file takes the place of the old one, and the version of the user is kept.
//!
//! It knows nothing of what is in a file, so a [`Target`](crate::Target) for any format can use it.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

/// What to leave beside a file that is changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Keep {
    /// The file as the user left it, with `.bak` after its name, or `.2.bak` and so on when there is another backup.
    /// Edits in a row have one, from before the first of them.
    #[default]
    Beside,
    /// Nothing, for a folder with versions of its own.
    Nothing,
}

/// Why [`replace`] left a file as it was.
#[derive(Debug)]
#[non_exhaustive]
pub enum ReplaceError {
    /// This file is no longer what the change was made from: read it again.
    Changed(PathBuf),
    /// This file may not be written.
    ReadOnly(PathBuf),
    /// The design tool has the file open, or one that crashed left its lock file behind.
    Open {
        /// The lock file.
        lock: PathBuf,
    },
    /// Another edit of the file is at work, or one was interrupted.
    Busy {
        /// The folder that says so. After an interrupted edit it can be deleted.
        staging: PathBuf,
    },
    /// A file cannot be read or written.
    Io {
        /// The file.
        path: PathBuf,
        /// What the system says.
        error: io::Error,
    },
}

impl std::fmt::Display for ReplaceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Changed(path) => {
                write!(f, "{} changed meanwhile: read it again", path.display())
            }
            Self::ReadOnly(path) => write!(f, "{} is read-only", path.display()),
            Self::Open { lock } => write!(
                f,
                "the file is open in its design tool: close it first. When it is not, delete {}",
                lock.display()
            ),
            Self::Busy { staging } => write!(
                f,
                "{} exists: another edit is at work, or one was interrupted. In that case delete it; the file and its \
                 backups are beside it",
                staging.display()
            ),
            Self::Io { path, error } => write!(f, "{}: {error}", path.display()),
        }
    }
}

impl std::error::Error for ReplaceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { error, .. } => Some(error),
            Self::Changed(_) | Self::ReadOnly(_) | Self::Open { .. } | Self::Busy { .. } => None,
        }
    }
}

fn io_error(path: &Path) -> impl Fn(io::Error) -> ReplaceError {
    move |error| ReplaceError::Io {
        path: path.to_owned(),
        error,
    }
}

/// What this program wrote to a file.
struct Wrote {
    content: u64,
    /// Where the file is as it was before the first of the edits in a row.
    backup: PathBuf,
}

/// The files this program changed. Edits of one file come from many places, each with only the path
/// at hand, and none may take the last one's work for the user's.
static WROTE: Mutex<BTreeMap<PathBuf, Wrote>> = Mutex::new(BTreeMap::new());

fn content(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

/// The file that a link stands for, so that the link stays one.
fn real(path: &Path) -> PathBuf {
    let link = fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
    let real = link.then(|| fs::canonicalize(path).ok()).flatten();
    real.unwrap_or_else(|| path.to_owned())
}

/// One name for all spellings of a path.
fn key(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())
}

fn beside(path: &Path, end: &str) -> PathBuf {
    let mut name = path.to_owned().into_os_string();
    name.push(".");
    name.push(end);
    name.into()
}

/// Where the user's version of a file goes, and whether it is there already.
struct Backup {
    path: PathBuf,
    kept: bool,
}

impl Backup {
    /// The backup for the file at `path`, which holds `bytes`. When this program wrote them, it is
    /// the one from before. Else it is the first name that is free or has these very bytes: no
    /// earlier backup is ever replaced.
    fn of(path: &Path, bytes: &[u8]) -> Self {
        let wrote = WROTE.lock().unwrap_or_else(PoisonError::into_inner);
        let before = wrote.get(&key(path));
        let before = before.filter(|w| w.content == content(bytes) && w.backup.is_file());
        if let Some(before) = before {
            return Self {
                path: before.backup.clone(),
                kept: true,
            };
        }
        drop(wrote);
        let mut number = 1_u32;
        loop {
            let name = match number {
                1 => beside(path, "bak"),
                n => beside(path, &format!("{n}.bak")),
            };
            match fs::symlink_metadata(&name) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    return Self {
                        path: name,
                        kept: false,
                    };
                }
                Ok(meta)
                    if meta.is_file()
                        && meta.len() == bytes.len() as u64
                        && fs::read(&name).is_ok_and(|b| b == bytes) =>
                {
                    return Self {
                        path: name,
                        kept: true,
                    };
                }
                _ => number += 1,
            }
        }
    }

    /// Keeps the file at `path`, which holds `bytes`, under the backup's name.
    fn keep(&self, path: &Path, bytes: &[u8], stage: &Path) -> io::Result<()> {
        // A second name for the same data needs no room and cannot be left half written.
        if fs::hard_link(path, &self.path).is_ok() {
            // Whoever saved it last may not have flushed it, and this may not be allowed to.
            if let Ok(file) = File::options().write(true).open(&self.path) {
                file.sync_all()?;
            }
            return Ok(());
        }
        // Some file systems have no such names.
        let copy = stage.join("original");
        write_through(&copy, bytes, None)?;
        fs::rename(&copy, &self.path)
    }
}

/// Where the file at `path` is, or will be with the next edit that keeps it, as the user left it. This looks at the
/// files on disk.
pub fn backup_of(path: &Path) -> PathBuf {
    let path = &real(path);
    match fs::read(path) {
        Ok(bytes) => Backup::of(path, &bytes).path,
        Err(_) => beside(path, "bak"),
    }
}

/// Writes a new file, and returns when its data is on the disk: a rename can get there first, and
/// a power cut would then leave a name without its data.
fn write_through(
    path: &Path,
    bytes: &[u8],
    permissions: Option<fs::Permissions>,
) -> io::Result<()> {
    let mut file = File::create_new(path)?;
    file.write_all(bytes)?;
    if let Some(permissions) = permissions {
        fs::set_permissions(path, permissions)?;
    }
    file.sync_all()
}

/// Fails when the design tool has the file open: it would write its own version back.
fn closed(lock: Option<PathBuf>) -> Result<(), ReplaceError> {
    let Some(lock) = lock else {
        return Ok(());
    };
    match lock.try_exists() {
        Ok(false) => Ok(()),
        Ok(true) => Err(ReplaceError::Open { lock }),
        Err(error) => Err(ReplaceError::Io { path: lock, error }),
    }
}

/// Puts `new` in the place of `old` in the file at `path`, which can be of any kind. Gives where the version of the
/// user is with [`Keep::Beside`].
///
/// `lock` names the file that the design tool puts beside one it has open: for a link it is asked for the link and
/// for the file behind it. For a tool without one it is `|_| None`.
///
/// The new file is on the disk before it takes the name in one step, and a link stays one. While it works there is a
/// folder with `.editing` after the name, so that two edits do not meet.
///
/// ```
/// use ecad_edit::file::{Keep, ReplaceError, replace};
///
/// # let folder = std::env::temp_dir().join(format!("ecad-edit-doc-{}", std::process::id()));
/// # std::fs::create_dir_all(&folder)?;
/// let path = folder.join("board.txt");
/// std::fs::write(&path, "one")?;
/// let lock = |p: &std::path::Path| Some(p.with_extension("lck"));
/// let backup = replace(&path, b"one", b"two", Keep::Beside, lock)?;
/// assert_eq!(std::fs::read(backup.expect("a backup"))?, b"one");
/// // The file is not what the next change was made from.
/// let late = replace(&path, b"one", b"three", Keep::Beside, lock);
/// assert!(matches!(late, Err(ReplaceError::Changed(_))));
/// # std::fs::remove_dir_all(&folder)?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # Errors
/// [`ReplaceError`]. The file is as before then.
pub fn replace(
    path: &Path,
    old: &[u8],
    new: &[u8],
    keep: Keep,
    lock: impl Fn(&Path) -> Option<PathBuf>,
) -> Result<Option<PathBuf>, ReplaceError> {
    closed(lock(path))?;
    let path = &real(path);
    closed(lock(path))?;
    let failed = io_error(path);
    let permissions = fs::metadata(path).map_err(&failed)?.permissions();
    if permissions.readonly() {
        return Err(ReplaceError::ReadOnly(path.clone()));
    }
    // Own the staging directory exclusively so two edits cannot share scratch files.
    let stage = beside(path, "editing");
    fs::create_dir(&stage).map_err(|e| match e.kind() {
        io::ErrorKind::AlreadyExists => ReplaceError::Busy {
            staging: stage.clone(),
        },
        _ => io_error(&stage)(e),
    })?;
    let written = stage.join("document");
    let swap = || {
        write_through(&written, new, Some(permissions)).map_err(io_error(&written))?;
        // Someone may have saved while this was at work.
        if fs::read(path).map_err(&failed)? != old {
            return Err(ReplaceError::Changed(path.clone()));
        }
        let backup = match keep {
            Keep::Beside => Some(Backup::of(path, old)),
            Keep::Nothing => None,
        };
        let made = backup.as_ref().filter(|b| !b.kept);
        if let Some(backup) = made {
            let kept = backup.keep(path, old, &stage);
            kept.map_err(io_error(&backup.path))?;
        }
        // Windows can allow a read but refuse replacement while an editor has the file open.
        if let Err(error) = fs::rename(&written, path) {
            if let Some(backup) = made {
                fs::remove_file(&backup.path).map_err(io_error(&backup.path))?;
            }
            return Err(failed(error));
        }
        let Some(backup) = backup else {
            return Ok(None);
        };
        let wrote = Wrote {
            content: content(new),
            backup: backup.path.clone(),
        };
        let mut all = WROTE.lock().unwrap_or_else(PoisonError::into_inner);
        all.insert(key(path), wrote);
        Ok(Some(backup.path))
    };
    let done = swap();
    // What is left of a failed edit.
    let _ = fs::remove_file(&written);
    let _ = fs::remove_file(stage.join("original"));
    let _ = fs::remove_dir(&stage);
    done
}
