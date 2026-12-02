use crate::priority::SubtreeTier;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

const MAX_FOLDERS: usize = 64;
const MAX_FOLDER_BYTES: usize = 4096;
const MAX_FOLDER_DEPTH: usize = 32;

/// Scheduling hints ordered from most to least preferred.
pub struct FolderHints(HashMap<PathBuf, usize>);

impl FolderHints {
    /// Largest accepted NUL-separated filesystem path buffer.
    pub const MAX_BUFFER_BYTES: usize = 64 * 1024;

    /// Accepts NUL-terminated relative filesystem paths. Invalid entries are ignored.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > Self::MAX_BUFFER_BYTES {
            return None;
        }
        let terminated = bytes.iter().rposition(|&byte| byte == 0)?;
        let mut hints = HashMap::new();
        for (ordinal, path) in bytes[..terminated]
            .split(|&byte| byte == 0)
            .take(MAX_FOLDERS)
            .enumerate()
        {
            let mut components = path.split(|&byte| byte == b'/');
            if path.len() > MAX_FOLDER_BYTES
                || components.clone().count() > MAX_FOLDER_DEPTH
                || components.any(|part| matches!(part, b"" | b"." | b".."))
            {
                continue;
            }
            let mut relative = Path::new(OsStr::from_bytes(path));
            while !relative.as_os_str().is_empty() {
                hints.entry(relative.to_path_buf()).or_insert(ordinal);
                relative = relative.parent().expect("nonempty relative path");
            }
        }
        (!hints.is_empty()).then_some(Self(hints))
    }

    pub(crate) fn scope(self, root: PathBuf) -> ScopedFolderHints {
        ScopedFolderHints { root, hints: self }
    }
}

pub(crate) struct ScopedFolderHints {
    root: PathBuf,
    hints: FolderHints,
}

impl ScopedFolderHints {
    pub(crate) fn ordinal(&self, canonical: &Path, tier: SubtreeTier) -> Option<usize> {
        if !matches!(tier, SubtreeTier::CuratedRoot | SubtreeTier::User) {
            return None;
        }
        let relative = canonical.strip_prefix(&self.root).ok()?;
        self.hints.0.get(relative).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_hints_and_paths_outside_the_root_cannot_set_an_ordinal() {
        let hints = FolderHints::from_bytes(
            b"../elsewhere\0/absolute\0a/../escaped\0b//empty\0c/./dot\0d/\0\0good/child\0unfinished",
        )
        .unwrap()
        .scope(PathBuf::from("/scope"));
        for path in [
            "/elsewhere",
            "/absolute",
            "/scope",
            "/scope/a",
            "/scope/b",
            "/scope/c",
            "/scope/d",
            "/scope/unfinished",
            "/scope-other/good",
        ] {
            assert_eq!(
                hints.ordinal(Path::new(path), SubtreeTier::User),
                None,
                "{path}"
            );
        }
        assert_eq!(
            hints.ordinal(Path::new("/scope/good"), SubtreeTier::User),
            Some(7)
        );
        assert_eq!(
            hints.ordinal(Path::new("/scope/good/child"), SubtreeTier::User),
            Some(7)
        );
    }
}
