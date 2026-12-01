use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) fn automatic_search_home(cancel: &AtomicBool) -> Option<(PathBuf, MusicExclusion)> {
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    // On macOS, home_dir falls back to the account record if HOME is unset or empty.
    let home = std::env::home_dir().filter(|home| home.is_absolute())?;
    let exclusion = MusicExclusion::for_home(&home)?;
    Some((home, exclusion))
}

// The home directory has the same identity through macOS's Data-volume
// firmlink and its ordinary path. Identify the parent without probing Music.
#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct MusicExclusion {
    device: u64,
    inode: u64,
}

impl MusicExclusion {
    pub(super) fn for_home(home: &Path) -> Option<Self> {
        let metadata = fs::metadata(home).ok()?;
        metadata.is_dir().then(|| Self {
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }

    pub(super) fn excludes(self, parent: &Path, name: &OsStr) -> bool {
        name.eq_ignore_ascii_case("Music") && Self::for_home(parent) == Some(self)
    }

    pub(super) fn resolve_directory(self, path: &Path, cancel: &AtomicBool) -> Option<PathBuf> {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let absolute = std::path::absolute(path).ok()?;
        self.resolve(&absolute, PathBuf::new(), &mut 32, cancel)
    }

    // Resolve only automatic root candidates. Check each potential Music
    // component before lstat, including inside absolute and relative symlinks.
    fn resolve(
        self,
        path: &Path,
        mut resolved: PathBuf,
        links_left: &mut usize,
        cancel: &AtomicBool,
    ) -> Option<PathBuf> {
        for component in path.components() {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            match component {
                Component::RootDir => resolved = PathBuf::from("/"),
                Component::CurDir => {}
                Component::ParentDir => {
                    resolved.pop();
                }
                Component::Normal(name) => {
                    if self.excludes(&resolved, name) {
                        return None;
                    }
                    let next = resolved.join(name);
                    let kind = fs::symlink_metadata(&next).ok()?.file_type();
                    if kind.is_symlink() {
                        *links_left = links_left.checked_sub(1)?;
                        if cancel.load(Ordering::Relaxed) {
                            return None;
                        }
                        let target = fs::read_link(next).ok()?;
                        resolved = self.resolve(&target, resolved, links_left, cancel)?;
                    } else if kind.is_dir() {
                        resolved = next;
                    } else {
                        return None;
                    }
                }
                Component::Prefix(_) => return None,
            }
        }
        Some(resolved)
    }
}
