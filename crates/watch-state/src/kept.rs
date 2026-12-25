//! A file's contents, kept in memory until the file changes.
//!
//! A page asks for the records on every draw. The files are replaced whole, so
//! one `stat` says whether what was read last still stands.

use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

/// What tells one version of a file from another.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    modified: SystemTime,
    len: u64,
    /// A replaced file is another inode, even inside one tick of the clock.
    inode: u64,
}

impl Stamp {
    fn of(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        Some(Self { modified: meta.modified().ok()?, len: meta.len(), inode: inode(&meta) })
    }
}

#[cfg(unix)]
fn inode(meta: &Metadata) -> u64 {
    std::os::unix::fs::MetadataExt::ino(meta)
}

#[cfg(not(unix))]
fn inode(_: &Metadata) -> u64 {
    0
}

/// The last file read, as `T`.
pub struct Kept<T>(Mutex<Option<(PathBuf, Stamp, Arc<T>)>>);

impl<T> Kept<T> {
    pub const fn new() -> Self {
        Self(Mutex::new(None))
    }

    /// What `load` made of `path`, asked again only when the file changed.
    pub fn get(&self, path: &Path, load: impl FnOnce() -> T) -> Arc<T> {
        // Taken before the read: a write that lands meanwhile is seen next time.
        let Some(stamp) = Stamp::of(path) else { return Arc::new(load()) };
        if let Some((_, _, value)) = self.lock().as_ref().filter(|(at, seen, _)| at == path && *seen == stamp) {
            return value.clone();
        }
        let value = Arc::new(load());
        *self.lock() = Some((path.to_path_buf(), stamp, value.clone()));
        value
    }

    /// This app wrote the file: the next [`Self::get`] reads it, whatever the
    /// clock says.
    pub fn forget(&self) {
        *self.lock() = None;
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<(PathBuf, Stamp, Arc<T>)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<T> Default for Kept<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_read_once_until_it_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.json");
        let kept = Kept::new();
        let read = || std::fs::read_to_string(&path).unwrap_or_default();
        assert_eq!(*kept.get(&path, read), "", "a file that is not there is not kept");
        std::fs::write(&path, "one").unwrap();
        let first = kept.get(&path, read);
        assert_eq!(*first, "one");
        assert!(Arc::ptr_eq(&first, &kept.get(&path, || unreachable!("nothing changed"))));
        std::fs::write(&path, "three").unwrap();
        assert_eq!(*kept.get(&path, read), "three");
        kept.forget();
        assert_eq!(*kept.get(&path, || "asked again".to_owned()), "asked again");
    }
}
