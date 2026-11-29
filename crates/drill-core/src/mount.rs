use std::path::Path;

/// Returns whether a canonicalized path resides on an external, removable, or network mount.
pub(crate) fn is_external_mount(canonical_path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        matches!(
            canonical_path.components().next(),
            Some(Component::Prefix(prefix))
                if matches!(prefix.kind(), Prefix::UNC(_, _) | Prefix::VerbatimUNC(_, _))
        )
    }
    #[cfg(not(windows))]
    {
        is_external_unix_path(canonical_path, cfg!(target_os = "macos"))
    }
}

#[cfg(any(not(windows), test))]
pub(crate) fn is_external_unix_path(path: &Path, macos: bool) -> bool {
    if macos {
        // `/Volumes/<mount>` has at least 3 components: RootDir, "Volumes", and the mount name.
        // The boot drive (`/Volumes/Macintosh HD`) canonicalizes to `/`, which is excluded here.
        path.starts_with("/Volumes") && path.components().count() >= 3
    } else {
        ["/media", "/run/media", "/mnt", "/net"]
            .iter()
            .any(|prefix| path.starts_with(prefix))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_external_mount_detection_handles_macos_and_linux_paths() {
        // macOS
        assert!(is_external_unix_path(Path::new("/Volumes/Backup"), true));
        assert!(is_external_unix_path(
            Path::new("/Volumes/Backup/folder"),
            true
        ));
        assert!(!is_external_unix_path(Path::new("/"), true));
        assert!(!is_external_unix_path(Path::new("/Volumes"), true));
        assert!(!is_external_unix_path(Path::new("/Volumes/"), true));
        assert!(!is_external_unix_path(Path::new("/Volumes2/Backup"), true));
        assert!(!is_external_unix_path(Path::new("/Users/example"), true));
        assert!(!is_external_unix_path(
            Path::new("/System/Volumes/Data"),
            true
        ));

        // Linux / other Unix
        assert!(is_external_unix_path(Path::new("/media"), false));
        assert!(is_external_unix_path(Path::new("/media/user/usb"), false));
        assert!(is_external_unix_path(Path::new("/run/media"), false));
        assert!(is_external_unix_path(
            Path::new("/run/media/user/disk"),
            false
        ));
        assert!(is_external_unix_path(Path::new("/mnt"), false));
        assert!(is_external_unix_path(Path::new("/mnt/nas"), false));
        assert!(is_external_unix_path(Path::new("/net"), false));
        assert!(is_external_unix_path(Path::new("/net/filer/share"), false));
        assert!(!is_external_unix_path(Path::new("/run"), false));
        assert!(!is_external_unix_path(Path::new("/run/media2/disk"), false));
        assert!(!is_external_unix_path(Path::new("/mnt2/local"), false));
        assert!(!is_external_unix_path(Path::new("/home/user"), false));
        assert!(!is_external_unix_path(Path::new("/Volumes/Backup"), false));
    }

    #[cfg(windows)]
    #[test]
    fn windows_native_component_detection_matches_unc_prefixes() {
        assert!(is_external_mount(Path::new(r"\\server\share\dir")));
        assert!(is_external_mount(Path::new(r"\\?\UNC\server\share\dir")));
        assert!(!is_external_mount(Path::new(r"C:\Users")));
        assert!(!is_external_mount(Path::new(r"\\?\C:\Users")));
    }
}
