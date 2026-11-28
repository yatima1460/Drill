use std::cmp::Reverse;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum SubtreeTier {
    CuratedRoot = 0,
    User = 1,
    BlackHole = 2,
    SystemHidden = 3,
}

pub(crate) type Priority = Reverse<(SubtreeTier, usize, usize, Reverse<u64>, PathBuf)>;

const UNIX_SYSTEM_PREFIXES: &[&str] = &[
    "System", "Library", "private", "usr", "bin", "sbin", "proc", "sys", "dev",
];

const BLACK_HOLE_NAMES: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    ".venv",
    ".cache",
    ".gradle",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".npm",
    ".cargo",
    "node_modules",
    "target",
    "dist",
    "build",
    "__pycache__",
    "venv",
    "appdata",
];

const CURATED_USER_FOLDERS: &[&str] = &[
    "desktop",
    "documents",
    "downloads",
    "pictures",
    "movies",
    "videos",
    "music",
    "saved games",
    "applications",
];

const WINDOWS_GAME_CHILD_PREFIXES: &[&[&str]] = &[
    &["program files (x86)", "steam", "steamapps", "common"],
    &["program files", "steam", "steamapps", "common"],
    &["steamlibrary", "steamapps", "common"],
    &["games"],
    &["riot games"],
    &["xboxgames"],
    &["ubisoft game launcher", "games"],
    &["battle.net"],
    &["origin games"],
    &["ea games"],
    &["amazon games", "library"],
    &["unreal engine"],
];

const WINDOWS_GAME_EXACT: &[&[&str]] = &[
    &["gog games"],
    &["program files", "epic games"],
    &["program files (x86)", "epic games"],
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum PathRoot {
    UnixRoot,
    WindowsDrive(u8),
    WindowsUnc,
    Relative,
}

struct ParsedPath<'a> {
    root: PathRoot,
    components: Vec<&'a str>,
}

impl<'a> ParsedPath<'a> {
    fn is_windows(&self) -> bool {
        matches!(self.root, PathRoot::WindowsDrive(_) | PathRoot::WindowsUnc) || cfg!(windows)
    }

    fn strip_prefix(&self, prefix: &ParsedPath<'_>) -> Option<&[&'a str]> {
        if self.root != prefix.root || self.components.len() < prefix.components.len() {
            return None;
        }
        let ignore_case = self.is_windows();
        if components_match(
            &self.components[..prefix.components.len()],
            &prefix.components,
            ignore_case,
        ) {
            Some(&self.components[prefix.components.len()..])
        } else {
            None
        }
    }
}

fn parse_path(text: &str) -> ParsedPath<'_> {
    let bytes = text.as_bytes();
    if bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes.len() == 2 || bytes[2] == b'\\' || bytes[2] == b'/')
    {
        return ParsedPath {
            root: PathRoot::WindowsDrive(bytes[0].to_ascii_lowercase()),
            components: text[2..]
                .split(['/', '\\'])
                .filter(|s| !s.is_empty())
                .collect(),
        };
    }
    if text.starts_with(r"\\") || (cfg!(windows) && text.starts_with("//")) {
        return ParsedPath {
            root: PathRoot::WindowsUnc,
            components: text[2..]
                .split(['/', '\\'])
                .filter(|s| !s.is_empty())
                .collect(),
        };
    }
    if text.starts_with('/') {
        return ParsedPath {
            root: PathRoot::UnixRoot,
            components: text.split('/').filter(|s| !s.is_empty()).collect(),
        };
    }
    let components = if cfg!(windows) {
        text.split(['/', '\\']).filter(|s| !s.is_empty()).collect()
    } else {
        text.split('/').filter(|s| !s.is_empty()).collect()
    };
    ParsedPath {
        root: PathRoot::Relative,
        components,
    }
}

fn components_match(actual: &[&str], expected: &[&str], ignore_case: bool) -> bool {
    actual.len() == expected.len()
        && actual.iter().zip(expected).all(|(a, b)| {
            if ignore_case {
                a.eq_ignore_ascii_case(b)
            } else {
                a == b
            }
        })
}

fn starts_with_ignore_ascii_case(text: &str, prefix: &str) -> bool {
    text.len() >= prefix.len()
        && text.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

fn ends_with_ignore_ascii_case(text: &str, suffix: &str) -> bool {
    text.len() >= suffix.len()
        && text.as_bytes()[text.len() - suffix.len()..].eq_ignore_ascii_case(suffix.as_bytes())
}

fn is_system_prefix(parsed: &ParsedPath<'_>, system_roots: &[PathBuf]) -> bool {
    if parsed.root == PathRoot::UnixRoot
        && parsed
            .components
            .first()
            .is_some_and(|first| UNIX_SYSTEM_PREFIXES.contains(first))
    {
        return true;
    }
    if parsed.root == PathRoot::WindowsDrive(b'c')
        && parsed.components.first().is_some_and(|first| {
            first.eq_ignore_ascii_case("windows") || first.eq_ignore_ascii_case("programdata")
        })
    {
        return true;
    }
    system_roots.iter().any(|root| {
        let root_text = root.to_string_lossy();
        let root_parsed = parse_path(&root_text);
        !root_parsed.components.is_empty() && parsed.strip_prefix(&root_parsed).is_some()
    })
}

fn is_black_hole_name(name: &str) -> bool {
    BLACK_HOLE_NAMES
        .iter()
        .any(|entry| name.eq_ignore_ascii_case(entry))
}

fn is_home_library(parsed: &ParsedPath<'_>, home: Option<&Path>) -> bool {
    let Some(home) = home else {
        return false;
    };
    let home_text = home.to_string_lossy();
    let home_parsed = parse_path(&home_text);
    let Some(rest) = parsed.strip_prefix(&home_parsed) else {
        return false;
    };
    let Some(first) = rest.first() else {
        return false;
    };
    let is_library = *first == "Library"
        || ((cfg!(target_os = "macos") || parsed.is_windows())
            && first.eq_ignore_ascii_case("library"));
    if !is_library {
        return false;
    }
    let is_icloud =
        rest.len() >= 3 && rest[1] == "Mobile Documents" && rest[2] == "com~apple~CloudDocs";
    !is_icloud
}

fn is_windows_game_root(components: &[&str]) -> bool {
    if components.len() == 1 && starts_with_ignore_ascii_case(components[0], "ue_") {
        return true;
    }
    if WINDOWS_GAME_EXACT
        .iter()
        .any(|expected| components_match(components, expected, true))
    {
        return true;
    }
    if WINDOWS_GAME_CHILD_PREFIXES.iter().any(|prefix| {
        components.len() == prefix.len() + 1
            && components_match(&components[..prefix.len()], prefix, true)
    }) {
        return true;
    }
    components.len() == 3
        && (components[0].eq_ignore_ascii_case("program files")
            || components[0].eq_ignore_ascii_case("program files (x86)"))
        && components[1].eq_ignore_ascii_case("epic games")
        && starts_with_ignore_ascii_case(components[2], "ue_")
}

fn is_curated_root(parsed: &ParsedPath<'_>, home: Option<&Path>) -> bool {
    if parsed.root == PathRoot::UnixRoot && parsed.components == ["Applications"] {
        return true;
    }
    if parsed.root == PathRoot::UnixRoot
        && parsed
            .components
            .ends_with(&["Library", "Mobile Documents", "com~apple~CloudDocs"])
    {
        return true;
    }
    if let Some(home) = home {
        let home_text = home.to_string_lossy();
        let home_parsed = parse_path(&home_text);
        if let Some(rest) = parsed.strip_prefix(&home_parsed) {
            if rest.len() == 1
                && CURATED_USER_FOLDERS
                    .iter()
                    .any(|folder| rest[0].eq_ignore_ascii_case(folder))
            {
                return true;
            }
            if rest.len() == 3
                && rest[0].eq_ignore_ascii_case("documents")
                && rest[1].eq_ignore_ascii_case("unreal projects")
            {
                return true;
            }
            if rest == ["Library", "Mobile Documents", "com~apple~CloudDocs"] {
                return true;
            }
        }
    }
    if matches!(parsed.root, PathRoot::WindowsDrive(_)) {
        return is_windows_game_root(&parsed.components);
    }
    false
}

pub(crate) fn current_home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

pub(crate) fn current_system_roots() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        ["SystemRoot", "ProgramData"]
            .into_iter()
            .filter_map(std::env::var_os)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .collect()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

pub(crate) fn root_tier(
    path: &Path,
    system_attribute: bool,
    home: Option<&Path>,
    system_roots: &[PathBuf],
) -> SubtreeTier {
    let text = path.to_string_lossy();
    let parsed = parse_path(&text);
    let leaf = parsed.components.last().copied().unwrap_or("");
    let base = dir_tier(path, leaf, system_attribute, home, system_roots);
    if base != SubtreeTier::User {
        return base;
    }
    if is_curated_root(&parsed, home) {
        SubtreeTier::CuratedRoot
    } else {
        SubtreeTier::User
    }
}

pub(crate) fn dir_tier(
    path: &Path,
    name: &str,
    system_attribute: bool,
    home: Option<&Path>,
    system_roots: &[PathBuf],
) -> SubtreeTier {
    if system_attribute {
        return SubtreeTier::SystemHidden;
    }
    let text = path.to_string_lossy();
    let parsed = parse_path(&text);
    if is_system_prefix(&parsed, system_roots) {
        return SubtreeTier::SystemHidden;
    }
    let leaf = if name.is_empty() {
        parsed.components.last().copied().unwrap_or("")
    } else {
        name
    };
    if leaf.ends_with('~') || ends_with_ignore_ascii_case(leaf, ".app") {
        return SubtreeTier::SystemHidden;
    }
    if is_black_hole_name(leaf)
        || parsed
            .components
            .iter()
            .any(|component| component.eq_ignore_ascii_case("appdata"))
        || is_home_library(&parsed, home)
    {
        return SubtreeTier::BlackHole;
    }
    if leaf.starts_with('.') {
        return SubtreeTier::SystemHidden;
    }
    SubtreeTier::User
}

pub(crate) fn child_tier(
    parent: SubtreeTier,
    path: &Path,
    name: &str,
    system_attribute: bool,
    home: Option<&Path>,
    system_roots: &[PathBuf],
) -> SubtreeTier {
    parent.max(dir_tier(path, name, system_attribute, home, system_roots))
}

pub(crate) fn rank_dir(path: PathBuf, tier: SubtreeTier, modified: u64) -> Priority {
    let depth = path.components().count();
    let len = path.to_string_lossy().len();
    Reverse((tier, depth, len, Reverse(modified), path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curated_roots_beat_generic_roots_unless_demoted() {
        let mac_home = Path::new("/Users/alice");
        for (path, sys_attr, expected) in [
            ("/Users/alice/Desktop", false, SubtreeTier::CuratedRoot),
            ("/Users/alice/Documents", false, SubtreeTier::CuratedRoot),
            (
                "/Users/alice/Library/Mobile Documents/com~apple~CloudDocs",
                false,
                SubtreeTier::CuratedRoot,
            ),
            ("/Applications", false, SubtreeTier::CuratedRoot),
            ("/Users/alice/Desktop", true, SubtreeTier::SystemHidden),
            ("/Users/alice/Library", false, SubtreeTier::BlackHole),
            ("/usr/bin", false, SubtreeTier::SystemHidden),
            ("/usr/local/bin", false, SubtreeTier::SystemHidden),
            ("/", false, SubtreeTier::User),
            ("/Users/alice/Projects", false, SubtreeTier::User),
        ] {
            assert_eq!(
                root_tier(Path::new(path), sys_attr, Some(mac_home), &[]),
                expected,
                "{path}"
            );
        }

        let win_home = Path::new(r"C:\Users\alice");
        for (path, expected) in [
            (r"C:\Users\alice\Saved Games", SubtreeTier::CuratedRoot),
            (
                r"D:\SteamLibrary\steamapps\common\Hades",
                SubtreeTier::CuratedRoot,
            ),
            (r"C:\Users\alice\AppData\Roaming", SubtreeTier::BlackHole),
            (r"C:\Users\alice\AppData\Local", SubtreeTier::BlackHole),
            (r"C:\", SubtreeTier::User),
            (r"C:\Windows", SubtreeTier::SystemHidden),
            (r"C:\ProgramData", SubtreeTier::SystemHidden),
        ] {
            assert_eq!(
                root_tier(Path::new(path), false, Some(win_home), &[]),
                expected,
                "{path}"
            );
        }
    }

    #[test]
    fn visible_non_dictionary_user_dirs_outrank_hidden_system_and_black_hole_dirs() {
        let home = Path::new("/Users/alice");
        let sys_resources = rank_dir(
            PathBuf::from("/System/Library/Resources"),
            dir_tier(
                Path::new("/System/Library/Resources"),
                "Resources",
                false,
                Some(home),
                &[],
            ),
            1_000,
        );
        let usr_doc = rank_dir(
            PathBuf::from("/usr/share/doc"),
            dir_tier(Path::new("/usr/share/doc"), "doc", false, Some(home), &[]),
            1_000,
        );
        let dot_hidden = rank_dir(
            PathBuf::from("/Users/alice/.hidden"),
            dir_tier(
                Path::new("/Users/alice/.hidden"),
                ".hidden",
                false,
                Some(home),
                &[],
            ),
            1_000,
        );
        let node_modules = rank_dir(
            PathBuf::from("/Users/alice/node_modules"),
            dir_tier(
                Path::new("/Users/alice/node_modules"),
                "node_modules",
                false,
                Some(home),
                &[],
            ),
            1_000,
        );
        let home_library = rank_dir(
            PathBuf::from("/Users/alice/Library"),
            dir_tier(
                Path::new("/Users/alice/Library"),
                "Library",
                false,
                Some(home),
                &[],
            ),
            1_000,
        );

        for name in ["my-project", "2026_vacanze", "日本語"] {
            let path = PathBuf::from(format!("/Users/alice/very/deep/folder/{name}"));
            let tier = dir_tier(&path, name, false, Some(home), &[]);
            assert_eq!(tier, SubtreeTier::User, "{name}");
            let user_rank = rank_dir(path, tier, 0);
            assert!(user_rank > sys_resources, "{name}");
            assert!(user_rank > usr_doc, "{name}");
            assert!(user_rank > dot_hidden, "{name}");
            assert!(user_rank > node_modules, "{name}");
            assert!(user_rank > home_library, "{name}");
        }
    }

    #[test]
    fn children_inherit_demoted_parent_tier() {
        let home = Path::new("/Users/alice");
        let cases: &[(&str, SubtreeTier, &[&str])] = &[
            (
                "/Users/alice/repo/.git",
                SubtreeTier::BlackHole,
                &["objects"],
            ),
            ("/Users/alice/repo/.git", SubtreeTier::BlackHole, &["refs"]),
            (
                "/Users/alice/app/node_modules",
                SubtreeTier::BlackHole,
                &["chalk", "source"],
            ),
            (
                "/Applications/Foo.app",
                SubtreeTier::SystemHidden,
                &["Contents", "Resources"],
            ),
            ("/Users/alice/Library", SubtreeTier::BlackHole, &["Caches"]),
        ];
        for (start, expected_tier, chain) in cases {
            let mut path = PathBuf::from(start);
            let start_name = path.file_name().unwrap().to_str().unwrap();
            let mut tier = dir_tier(&path, start_name, false, Some(home), &[]);
            assert_eq!(tier, *expected_tier, "{start}");
            for child in *chain {
                path.push(child);
                tier = child_tier(tier, &path, child, false, Some(home), &[]);
                assert_eq!(tier, *expected_tier, "{}", path.display());
            }
        }
    }

    #[test]
    fn windows_prefix_matching_is_case_insensitive_and_component_bounded() {
        let custom_roots = [
            PathBuf::from(r"D:\WinRoot"),
            PathBuf::from(r"E:\ProgramData"),
        ];
        assert_eq!(
            dir_tier(
                Path::new(r"c:\windows\system32"),
                "system32",
                false,
                None,
                &custom_roots
            ),
            SubtreeTier::SystemHidden
        );
        assert_eq!(
            dir_tier(
                Path::new(r"d:\winroot\fonts"),
                "fonts",
                false,
                None,
                &custom_roots
            ),
            SubtreeTier::SystemHidden
        );
        assert_eq!(
            dir_tier(
                Path::new(r"C:\WindowsBackup"),
                "WindowsBackup",
                false,
                None,
                &custom_roots
            ),
            SubtreeTier::User
        );
        assert_eq!(
            dir_tier(
                Path::new(r"D:\WinRootBackup"),
                "WinRootBackup",
                false,
                None,
                &custom_roots
            ),
            SubtreeTier::User
        );
    }
}
