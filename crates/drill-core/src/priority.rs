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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PlatformPolicy {
    MacOs,
    Windows,
    Linux,
}

impl PlatformPolicy {
    pub(crate) const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(windows) {
            Self::Windows
        } else {
            Self::Linux
        }
    }

    const fn windows_separators(self) -> bool {
        matches!(self, Self::Windows)
    }
}

const UNIX_SYSTEM_PREFIXES: &[&str] = &[
    "System", "Library", "private", "usr", "bin", "sbin", "proc", "sys", "dev",
];

const MACOS_DATA_VOLUME: &[&str] = &["System", "Volumes", "Data"];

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
    Rooted,
    WindowsDrive(u8),
    WindowsUnc,
    Relative,
}

struct ParsedPath<'a> {
    root: PathRoot,
    components: Vec<&'a str>,
}

struct OwnedParsedPath {
    root: PathRoot,
    components: Vec<String>,
}

impl ParsedPath<'_> {
    fn to_owned(&self) -> OwnedParsedPath {
        OwnedParsedPath {
            root: self.root,
            components: self.components.iter().map(|s| (*s).to_owned()).collect(),
        }
    }
}

impl<'a> ParsedPath<'a> {
    fn is_windows(&self, policy: PlatformPolicy) -> bool {
        matches!(self.root, PathRoot::WindowsDrive(_) | PathRoot::WindowsUnc)
            || policy.windows_separators()
    }

    fn strip_prefix<S: AsRef<str>>(
        &self,
        prefix_root: PathRoot,
        prefix_components: &[S],
        policy: PlatformPolicy,
    ) -> Option<&[&'a str]> {
        if self.root != prefix_root || self.components.len() < prefix_components.len() {
            return None;
        }
        let ignore_case = self.is_windows(policy);
        if components_match(
            &self.components[..prefix_components.len()],
            prefix_components,
            ignore_case,
        ) {
            Some(&self.components[prefix_components.len()..])
        } else {
            None
        }
    }
}

fn split_components(text: &str, split_backslash: bool) -> Vec<&str> {
    let keep = |s: &&str| !s.is_empty() && *s != ".";
    if split_backslash {
        text.split(['/', '\\']).filter(keep).collect()
    } else {
        text.split('/').filter(keep).collect()
    }
}

fn windows_drive_prefix(text: &str) -> Option<(u8, &str)> {
    let bytes = text.as_bytes();
    if bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes.len() == 2 || bytes[2] == b'\\' || bytes[2] == b'/')
    {
        Some((bytes[0].to_ascii_lowercase(), &text[2..]))
    } else {
        None
    }
}

fn strip_verbatim_prefix(text: &str, windows_seps: bool) -> Option<&str> {
    text.strip_prefix(r"\\?\")
        .or_else(|| text.strip_prefix(r"\\.\"))
        .or_else(|| {
            if windows_seps {
                text.strip_prefix("//?/")
                    .or_else(|| text.strip_prefix("//./"))
            } else {
                None
            }
        })
}

fn parse_path_with(text: &str, windows_seps: bool) -> ParsedPath<'_> {
    if let Some(rest) = strip_verbatim_prefix(text, windows_seps) {
        if rest.len() >= 4
            && rest.as_bytes()[..3].eq_ignore_ascii_case(b"unc")
            && matches!(rest.as_bytes()[3], b'\\' | b'/')
        {
            return ParsedPath {
                root: PathRoot::WindowsUnc,
                components: split_components(&rest[4..], true),
            };
        }
        if let Some((drive, tail)) = windows_drive_prefix(rest) {
            return ParsedPath {
                root: PathRoot::WindowsDrive(drive),
                components: split_components(tail, true),
            };
        }
        return ParsedPath {
            root: PathRoot::WindowsUnc,
            components: split_components(rest, true),
        };
    }
    if let Some((drive, tail)) = windows_drive_prefix(text) {
        return ParsedPath {
            root: PathRoot::WindowsDrive(drive),
            components: split_components(tail, true),
        };
    }
    if text.starts_with(r"\\") || (windows_seps && text.starts_with("//")) {
        return ParsedPath {
            root: PathRoot::WindowsUnc,
            components: split_components(&text[2..], true),
        };
    }
    if text.starts_with('/') || (windows_seps && text.starts_with('\\')) {
        return ParsedPath {
            root: PathRoot::Rooted,
            components: split_components(&text[1..], windows_seps),
        };
    }
    ParsedPath {
        root: PathRoot::Relative,
        components: split_components(text, windows_seps),
    }
}

fn components_match<A: AsRef<str>, B: AsRef<str>>(
    actual: &[A],
    expected: &[B],
    ignore_case: bool,
) -> bool {
    actual.len() == expected.len()
        && actual.iter().zip(expected).all(|(a, b)| {
            if ignore_case {
                a.as_ref().eq_ignore_ascii_case(b.as_ref())
            } else {
                a.as_ref() == b.as_ref()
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

fn is_black_hole_name(name: &str) -> bool {
    BLACK_HOLE_NAMES
        .iter()
        .any(|entry| name.eq_ignore_ascii_case(entry))
}

fn dir_name_tier(name: &str) -> SubtreeTier {
    if name.ends_with('~') || ends_with_ignore_ascii_case(name, ".app") {
        return SubtreeTier::SystemHidden;
    }
    if is_black_hole_name(name) {
        return SubtreeTier::BlackHole;
    }
    if name.starts_with('.') && name != "." && name != ".." {
        return SubtreeTier::SystemHidden;
    }
    SubtreeTier::User
}

fn is_local_programs(components: &[&str]) -> bool {
    components.len() >= 2
        && components[0].eq_ignore_ascii_case("local")
        && components[1].eq_ignore_ascii_case("programs")
}

fn first_appdata(components: &[&str]) -> Option<usize> {
    components
        .iter()
        .position(|component| component.eq_ignore_ascii_case("appdata"))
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

pub(crate) struct PriorityContext {
    home: Option<OwnedParsedPath>,
    resolved_home: Option<OwnedParsedPath>,
    system_roots: Vec<OwnedParsedPath>,
    platform: PlatformPolicy,
}

impl PriorityContext {
    pub(crate) fn from_env() -> Self {
        let home = current_home();
        let system_roots = current_system_roots();
        Self::with_native_home(home.as_deref(), &system_roots)
    }

    pub(crate) fn with_native_home(home: Option<&Path>, system_roots: &[PathBuf]) -> Self {
        let context = Self::with_policy(home, system_roots, PlatformPolicy::current());
        #[cfg(windows)]
        let context = {
            // Root canonicalization can expand an 8.3 profile path or follow a junction.
            let resolved = home.and_then(|path| std::fs::canonicalize(path).ok());
            context.with_resolved_home(resolved.as_deref())
        };
        context
    }

    pub(crate) fn with_policy(
        home: Option<&Path>,
        system_roots: &[PathBuf],
        platform: PlatformPolicy,
    ) -> Self {
        let windows_seps = platform.windows_separators();
        let home =
            home.map(|path| parse_path_with(&path.to_string_lossy(), windows_seps).to_owned());
        let system_roots = system_roots
            .iter()
            .filter_map(|root| {
                let text = root.to_string_lossy();
                let parsed = parse_path_with(&text, windows_seps);
                (parsed.root != PathRoot::Relative && !parsed.components.is_empty())
                    .then(|| parsed.to_owned())
            })
            .collect();
        Self {
            home,
            resolved_home: None,
            system_roots,
            platform,
        }
    }

    #[cfg(any(windows, test))]
    fn with_resolved_home(mut self, resolved_home: Option<&Path>) -> Self {
        self.resolved_home = resolved_home.map(|path| {
            parse_path_with(&path.to_string_lossy(), self.platform.windows_separators()).to_owned()
        });
        self
    }

    fn is_system_prefix(&self, parsed: &ParsedPath<'_>) -> bool {
        if parsed.root == PathRoot::Rooted
            && parsed
                .components
                .first()
                .is_some_and(|first| UNIX_SYSTEM_PREFIXES.contains(first))
        {
            return true;
        }
        if let PathRoot::WindowsDrive(drive) = parsed.root {
            if parsed.components.first().is_some_and(|first| {
                first.eq_ignore_ascii_case("$Recycle.Bin")
                    || first.eq_ignore_ascii_case("System Volume Information")
                    || (drive == b'c'
                        && (first.eq_ignore_ascii_case("windows")
                            || first.eq_ignore_ascii_case("programdata")))
            }) {
                return true;
            }
        }
        self.system_roots.iter().any(|root| {
            parsed
                .strip_prefix(root.root, &root.components, self.platform)
                .is_some()
        })
    }

    fn is_windows_appdata_black_hole(&self, parsed: &ParsedPath<'_>) -> bool {
        if self.platform != PlatformPolicy::Windows {
            return false;
        }
        let components = self
            .home
            .as_ref()
            .and_then(|home| parsed.strip_prefix(home.root, &home.components, self.platform))
            .unwrap_or(&parsed.components);
        first_appdata(components).is_some_and(|idx| !is_local_programs(&components[idx + 1..]))
    }

    fn is_home_library(&self, parsed: &ParsedPath<'_>) -> bool {
        if self.platform != PlatformPolicy::MacOs {
            return false;
        }
        let Some(home) = &self.home else {
            return false;
        };
        let Some(rest) = parsed.strip_prefix(home.root, &home.components, self.platform) else {
            return false;
        };
        let Some(first) = rest.first() else {
            return false;
        };
        if !first.eq_ignore_ascii_case("library") {
            return false;
        }
        let is_icloud = rest.len() >= 3
            && rest[1].eq_ignore_ascii_case("mobile documents")
            && rest[2].eq_ignore_ascii_case("com~apple~clouddocs");
        !is_icloud
    }

    fn is_curated_root(&self, parsed: &ParsedPath<'_>) -> bool {
        if parsed.root == PathRoot::Rooted && parsed.components == ["Applications"] {
            return true;
        }
        if let Some(home) = &self.home {
            if let Some(rest) = parsed.strip_prefix(home.root, &home.components, self.platform) {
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
                if self.platform == PlatformPolicy::MacOs
                    && rest.len() == 3
                    && rest[0].eq_ignore_ascii_case("library")
                    && rest[1].eq_ignore_ascii_case("mobile documents")
                    && rest[2].eq_ignore_ascii_case("com~apple~clouddocs")
                {
                    return true;
                }
            }
        }
        if matches!(parsed.root, PathRoot::WindowsDrive(_)) {
            return is_windows_game_root(&parsed.components);
        }
        false
    }

    pub(crate) fn root_tier(
        &self,
        path: &Path,
        canonical: &Path,
        system_attribute: bool,
    ) -> SubtreeTier {
        let text = path.to_string_lossy();
        let display = parse_path_with(&text, self.platform.windows_separators());
        if (system_attribute && !display.components.is_empty()) || self.is_system_prefix(&display) {
            return SubtreeTier::SystemHidden;
        }

        let canonical_text = canonical.to_string_lossy();
        let mut resolved = parse_path_with(&canonical_text, self.platform.windows_separators());
        let macos_root =
            self.platform == PlatformPolicy::MacOs && resolved.root == PathRoot::Rooted;
        if macos_root && resolved.components.starts_with(MACOS_DATA_VOLUME) {
            // The Data volume also contains ordinary paths such as /Users.
            resolved.components.drain(..MACOS_DATA_VOLUME.len());
        }
        // Resolving /var and /tmp inserts /private, even for ordinary search roots.
        let macos_variable_data = macos_root
            && matches!(
                resolved.components.as_slice(),
                ["private", "var" | "tmp", ..]
            );
        if !macos_variable_data && self.is_system_prefix(&resolved) {
            return SubtreeTier::SystemHidden;
        }
        let leaf = display.components.last().copied().unwrap_or("");
        let mut tier = dir_name_tier(leaf).max(self.resolved_root_name_tier(&resolved));
        if self.is_home_library(&display) || self.is_home_library(&resolved) {
            tier = tier.max(SubtreeTier::BlackHole);
        }
        if tier == SubtreeTier::User && self.is_curated_root(&display) {
            SubtreeTier::CuratedRoot
        } else {
            tier
        }
    }

    fn resolved_root_name_tier(&self, parsed: &ParsedPath<'_>) -> SubtreeTier {
        let components = self
            .resolved_home
            .as_ref()
            .or(self.home.as_ref())
            .and_then(|home| parsed.strip_prefix(home.root, &home.components, self.platform))
            .unwrap_or_else(|| match parsed.root {
                PathRoot::WindowsUnc => parsed.components.get(2..).unwrap_or_default(),
                _ => &parsed.components,
            });
        // Only the outer AppData that starts Local\Programs is exempt.
        let exempt_appdata = if self.platform == PlatformPolicy::Windows {
            first_appdata(components).filter(|&idx| is_local_programs(&components[idx + 1..]))
        } else {
            None
        };
        components
            .iter()
            .enumerate()
            .filter(|&(idx, _)| Some(idx) != exempt_appdata)
            .map(|(_, name)| dir_name_tier(name))
            .max()
            .unwrap_or(SubtreeTier::User)
    }

    pub(crate) fn dir_tier(&self, path: &Path, name: &str, system_attribute: bool) -> SubtreeTier {
        let text = path.to_string_lossy();
        let parsed = parse_path_with(&text, self.platform.windows_separators());
        let leaf = if name.is_empty() || name == "." {
            parsed.components.last().copied().unwrap_or("")
        } else {
            name
        };
        self.dir_tier_parsed(&parsed, leaf, system_attribute)
    }

    fn dir_tier_parsed(
        &self,
        parsed: &ParsedPath<'_>,
        leaf: &str,
        system_attribute: bool,
    ) -> SubtreeTier {
        if system_attribute || self.is_system_prefix(parsed) {
            return SubtreeTier::SystemHidden;
        }
        let name_tier = dir_name_tier(leaf);
        if name_tier != SubtreeTier::User {
            return name_tier;
        }
        if self.is_windows_appdata_black_hole(parsed) || self.is_home_library(parsed) {
            return SubtreeTier::BlackHole;
        }
        SubtreeTier::User
    }

    pub(crate) fn child_tier(
        &self,
        parent: SubtreeTier,
        path: &Path,
        name: &str,
        system_attribute: bool,
    ) -> SubtreeTier {
        let own = self.dir_tier(path, name, system_attribute);
        if own == SubtreeTier::User {
            parent
        } else {
            parent.max(own)
        }
    }
}

fn current_home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn current_system_roots() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        ["SystemRoot", "ProgramData"]
            .into_iter()
            .filter_map(std::env::var_os)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .collect()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

pub(crate) fn rank_dir(path: PathBuf, tier: SubtreeTier, modified: u64) -> Priority {
    let depth = path.components().count();
    let len = path.to_string_lossy().len();
    Reverse((tier, depth, len, Reverse(modified), path))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root_tier(context: &PriorityContext, path: &str, system_attribute: bool) -> SubtreeTier {
        let path = Path::new(path);
        context.root_tier(path, path, system_attribute)
    }

    #[test]
    fn curated_roots_beat_generic_roots_unless_demoted() {
        let mac_home = Path::new("/Users/alice");
        let mac = PriorityContext::with_policy(Some(mac_home), &[], PlatformPolicy::MacOs);
        for (path, sys_attr, expected) in [
            ("/Users/alice/Desktop", false, SubtreeTier::CuratedRoot),
            ("/Users/alice/Documents", false, SubtreeTier::CuratedRoot),
            ("/Users/alice/Desktop/.", false, SubtreeTier::CuratedRoot),
            (
                "/Users/alice/Library/Mobile Documents/com~apple~CloudDocs",
                false,
                SubtreeTier::CuratedRoot,
            ),
            (
                "/Users/alice/library/mobile documents/com~apple~clouddocs",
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
            assert_eq!(root_tier(&mac, path, sys_attr), expected, "{path}");
        }

        let win_home = Path::new(r"C:\Users\alice");
        let win = PriorityContext::with_policy(Some(win_home), &[], PlatformPolicy::Windows);
        for (path, expected) in [
            (r"C:\Users\alice\Saved Games", SubtreeTier::CuratedRoot),
            (r"\\?\C:\Users\alice\Desktop", SubtreeTier::CuratedRoot),
            (
                r"D:\SteamLibrary\steamapps\common\Hades",
                SubtreeTier::CuratedRoot,
            ),
            (r"C:\Users\alice\AppData\Roaming", SubtreeTier::BlackHole),
            (r"C:\Users\alice\AppData\Local", SubtreeTier::BlackHole),
            (r"C:\Users\alice\AppData\Local\Programs", SubtreeTier::User),
            (
                r"C:\Users\alice\AppData\Local\Programs\VSCode",
                SubtreeTier::User,
            ),
            (
                r"C:\Users\alice\AppData\Local\Programs\VSCode\AppData\Cache",
                SubtreeTier::BlackHole,
            ),
            (r"C:\", SubtreeTier::User),
            (r"C:\Windows", SubtreeTier::SystemHidden),
            (r"C:\ProgramData", SubtreeTier::SystemHidden),
        ] {
            assert_eq!(root_tier(&win, path, false), expected, "{path}");
        }
    }

    #[test]
    fn dot_and_dotdot_roots_remain_user_tier() {
        let ctx = PriorityContext::with_policy(
            Some(Path::new("/Users/alice")),
            &[],
            PlatformPolicy::MacOs,
        );
        assert_eq!(root_tier(&ctx, ".", false), SubtreeTier::User);
        assert_eq!(root_tier(&ctx, "..", false), SubtreeTier::User);
        assert_eq!(ctx.dir_tier(Path::new("."), ".", false), SubtreeTier::User);
        assert_eq!(
            ctx.dir_tier(Path::new(".."), "..", false),
            SubtreeTier::User
        );
        assert_eq!(
            root_tier(&ctx, "/Users/alice/Desktop/.", false),
            SubtreeTier::CuratedRoot
        );
    }

    #[test]
    fn windows_verbatim_unc_and_mixed_separator_paths() {
        let win = PriorityContext::with_policy(
            Some(Path::new("/home/user")),
            &[],
            PlatformPolicy::Windows,
        );
        assert_eq!(
            win.dir_tier(Path::new(r"\\?\C:\Windows\System32"), "System32", false),
            SubtreeTier::SystemHidden
        );
        assert_eq!(
            root_tier(&win, r"\\?\UNC\server\share", false),
            SubtreeTier::User
        );
        assert_eq!(
            root_tier(&win, r"/home/user\Desktop", false),
            SubtreeTier::CuratedRoot
        );
        let win_c = PriorityContext::with_policy(
            Some(Path::new(r"C:\Users\alice")),
            &[],
            PlatformPolicy::Windows,
        );
        assert_eq!(
            root_tier(&win_c, r"\\?\C:\Users\alice\Desktop", false),
            SubtreeTier::CuratedRoot
        );
    }

    #[test]
    fn visible_non_dictionary_user_dirs_outrank_hidden_system_and_black_hole_dirs() {
        let home = Path::new("/Users/alice");
        let mac = PriorityContext::with_policy(Some(home), &[], PlatformPolicy::MacOs);
        let sys_resources = rank_dir(
            PathBuf::from("/System/Library/Resources"),
            mac.dir_tier(Path::new("/System/Library/Resources"), "Resources", false),
            1_000,
        );
        let usr_doc = rank_dir(
            PathBuf::from("/usr/share/doc"),
            mac.dir_tier(Path::new("/usr/share/doc"), "doc", false),
            1_000,
        );
        let dot_hidden = rank_dir(
            PathBuf::from("/Users/alice/.hidden"),
            mac.dir_tier(Path::new("/Users/alice/.hidden"), ".hidden", false),
            1_000,
        );
        let node_modules = rank_dir(
            PathBuf::from("/Users/alice/node_modules"),
            mac.dir_tier(
                Path::new("/Users/alice/node_modules"),
                "node_modules",
                false,
            ),
            1_000,
        );
        let home_library = rank_dir(
            PathBuf::from("/Users/alice/Library"),
            mac.dir_tier(Path::new("/Users/alice/Library"), "Library", false),
            1_000,
        );

        for name in ["my-project", "2026_vacanze", "日本語"] {
            let path = PathBuf::from(format!("/Users/alice/very/deep/folder/{name}"));
            let tier = mac.dir_tier(&path, name, false);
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
    fn children_inherit_curated_and_demoted_parent_tiers() {
        let home = Path::new("/Users/alice");
        let mac = PriorityContext::with_policy(Some(home), &[], PlatformPolicy::MacOs);

        // CuratedRoot propagates through visible user folders until a demoted boundary.
        let desktop = root_tier(&mac, "/Users/alice/Desktop", false);
        assert_eq!(desktop, SubtreeTier::CuratedRoot);
        let project = mac.child_tier(
            desktop,
            Path::new("/Users/alice/Desktop/my-project"),
            "my-project",
            false,
        );
        assert_eq!(project, SubtreeTier::CuratedRoot);
        assert_eq!(
            mac.child_tier(
                project,
                Path::new("/Users/alice/Desktop/my-project/node_modules"),
                "node_modules",
                false,
            ),
            SubtreeTier::BlackHole
        );
        assert_eq!(
            mac.child_tier(
                project,
                Path::new("/Users/alice/Desktop/my-project/.hidden"),
                ".hidden",
                false,
            ),
            SubtreeTier::SystemHidden
        );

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
            let mut tier = mac.dir_tier(&path, start_name, false);
            assert_eq!(tier, *expected_tier, "{start}");
            for child in *chain {
                path.push(child);
                tier = mac.child_tier(tier, &path, child, false);
                assert_eq!(tier, *expected_tier, "{}", path.display());
            }
        }
    }

    #[test]
    fn roots_inside_demoted_subtrees_keep_their_ancestor_tier() {
        let mac = PriorityContext::with_policy(
            Some(Path::new("/Users/alice")),
            &[],
            PlatformPolicy::MacOs,
        );
        for (path, expected) in [
            ("/Users/alice/repo/.git/objects", SubtreeTier::BlackHole),
            (
                "/Users/alice/node_modules/chalk/src",
                SubtreeTier::BlackHole,
            ),
            ("/Users/alice/.hidden/.git", SubtreeTier::SystemHidden),
            (
                "/Applications/Foo.app/Contents/Resources",
                SubtreeTier::SystemHidden,
            ),
            ("/.Spotlight-V100/Store-V2", SubtreeTier::SystemHidden),
            ("/Users/alice/Desktop", SubtreeTier::CuratedRoot),
            ("/Users/alice/Desktop/project", SubtreeTier::User),
            ("/Users/alice/node_modules-backup/src", SubtreeTier::User),
        ] {
            assert_eq!(root_tier(&mac, path, false), expected, "{path}");
        }
        assert_eq!(
            mac.root_tier(
                Path::new("."),
                Path::new("/Users/alice/repo/.git/objects"),
                false,
            ),
            SubtreeTier::BlackHole
        );
    }

    #[test]
    fn dot_hidden_outranks_parent_library_or_appdata_and_policy_is_platform_scoped() {
        let mac = PriorityContext::with_policy(
            Some(Path::new("/Users/alice")),
            &[],
            PlatformPolicy::MacOs,
        );
        assert_eq!(
            mac.dir_tier(Path::new("/Users/alice/Library/.Trash"), ".Trash", false),
            SubtreeTier::SystemHidden
        );
        assert_eq!(
            mac.dir_tier(Path::new("/Users/alice/Library/.cache"), ".cache", false),
            SubtreeTier::BlackHole
        );

        let linux = PriorityContext::with_policy(
            Some(Path::new("/home/alice")),
            &[],
            PlatformPolicy::Linux,
        );
        assert_eq!(
            linux.dir_tier(Path::new("/home/alice/Library"), "Library", false),
            SubtreeTier::User
        );
        assert_eq!(
            linux.dir_tier(Path::new("/home/alice/appdata/Roaming"), "Roaming", false),
            SubtreeTier::User
        );

        let win = PriorityContext::with_policy(
            Some(Path::new(r"C:\Users\alice")),
            &[],
            PlatformPolicy::Windows,
        );
        assert_eq!(
            win.dir_tier(
                Path::new(r"C:\Users\alice\AppData\Local\.hidden"),
                ".hidden",
                false
            ),
            SubtreeTier::SystemHidden
        );
        assert_eq!(
            win.dir_tier(
                Path::new(r"C:\Users\alice\AppData\Local\Temp"),
                "Temp",
                false
            ),
            SubtreeTier::BlackHole
        );
        assert_eq!(
            win.dir_tier(
                Path::new(r"C:\Users\alice\AppData\Local\Programs\VSCode"),
                "VSCode",
                false
            ),
            SubtreeTier::User
        );
    }

    #[test]
    fn windows_prefix_matching_is_case_insensitive_and_component_bounded() {
        let custom_roots = [
            PathBuf::from(r"D:\WinRoot"),
            PathBuf::from(r"E:\ProgramData"),
            PathBuf::from("relative/ignored"),
        ];
        let win = PriorityContext::with_policy(None, &custom_roots, PlatformPolicy::Windows);
        assert_eq!(
            win.dir_tier(Path::new(r"c:\windows\system32"), "system32", false),
            SubtreeTier::SystemHidden
        );
        assert_eq!(
            win.dir_tier(Path::new(r"d:\winroot\fonts"), "fonts", false),
            SubtreeTier::SystemHidden
        );
        assert_eq!(
            win.dir_tier(Path::new(r"C:\WindowsBackup"), "WindowsBackup", false),
            SubtreeTier::User
        );
        assert_eq!(
            win.dir_tier(Path::new(r"D:\WinRootBackup"), "WinRootBackup", false),
            SubtreeTier::User
        );
        assert_eq!(
            win.dir_tier(Path::new("relative/ignored/file"), "file", false),
            SubtreeTier::User
        );
    }

    #[test]
    fn windows_drive_maintenance_subtrees_are_system_without_an_attribute() {
        let win = PriorityContext::with_policy(None, &[], PlatformPolicy::Windows);
        for (path, expected) in [
            (r"D:\$RECYCLE.BIN", SubtreeTier::SystemHidden),
            (r"D:\$Recycle.Bin\SID", SubtreeTier::SystemHidden),
            (
                r"\\?\E:\System Volume Information",
                SubtreeTier::SystemHidden,
            ),
            (
                r"E:\System Volume Information\Index",
                SubtreeTier::SystemHidden,
            ),
            (r"E:\Projects\$Recycle.Bin\SID", SubtreeTier::User),
            (r"E:\Projects\System Volume Information", SubtreeTier::User),
            (r"E:\System Volume Information Backup", SubtreeTier::User),
            (r"\\server\share\$Recycle.Bin\SID", SubtreeTier::User),
        ] {
            assert_eq!(root_tier(&win, path, false), expected, "{path}");
            assert_eq!(win.dir_tier(Path::new(path), "", false), expected, "{path}");
        }
        assert_eq!(
            win.root_tier(
                Path::new(r"E:\Projects\Index"),
                Path::new(r"E:\System Volume Information\Index"),
                false,
            ),
            SubtreeTier::SystemHidden
        );
    }

    #[test]
    fn resolved_linux_system_paths_demote_aliases() {
        let linux = PriorityContext::with_policy(None, &[], PlatformPolicy::Linux);
        for system_path in ["/proc/1", "/sys/devices"] {
            assert_eq!(
                linux.root_tier(Path::new("/work/alias"), Path::new(system_path), false),
                SubtreeTier::SystemHidden,
                "{system_path}"
            );
        }
    }

    #[test]
    fn resolved_macos_system_paths_demote_aliases_without_demoting_user_data() {
        let mac = PriorityContext::with_policy(
            Some(Path::new("/Users/alice")),
            &[],
            PlatformPolicy::MacOs,
        );
        for (requested, resolved, expected) in [
            (
                "/Users/alice/alias",
                "/System/Library/Fonts",
                SubtreeTier::SystemHidden,
            ),
            (
                "/Users/alice/alias",
                "/System/Volumes/Data/Library/Fonts",
                SubtreeTier::SystemHidden,
            ),
            (
                "/Users/alice/alias",
                "/System/Volumes/Data/Users/alice/projects",
                SubtreeTier::User,
            ),
            (
                "/Users/alice/Documents",
                "/System/Volumes/Data/Users/alice/Documents",
                SubtreeTier::CuratedRoot,
            ),
            (
                "/Users/alice/alias",
                "/System/Volumes/Data/Users/alice/Library/Caches",
                SubtreeTier::BlackHole,
            ),
            (
                "/var/folders/fixture",
                "/private/var/folders/fixture",
                SubtreeTier::User,
            ),
            (
                "/tmp/fixture",
                "/System/Volumes/Data/private/tmp/fixture",
                SubtreeTier::User,
            ),
            (
                "/private/var/folders/fixture",
                "/private/var/folders/fixture",
                SubtreeTier::SystemHidden,
            ),
        ] {
            assert_eq!(
                mac.root_tier(Path::new(requested), Path::new(resolved), false),
                expected,
                "{requested} -> {resolved}"
            );
        }
    }

    #[test]
    fn bare_volume_roots_ignore_system_attribute_and_utf8_verbatim_paths_do_not_panic() {
        let win = PriorityContext::with_policy(
            Some(Path::new(r"C:\Users\alice")),
            &[],
            PlatformPolicy::Windows,
        );
        assert_eq!(root_tier(&win, r"D:\", true), SubtreeTier::User);
        assert_eq!(root_tier(&win, r"\\?\D:\", true), SubtreeTier::User);
        assert_eq!(
            win.dir_tier(Path::new(r"\\?\éé\dir"), "dir", false),
            SubtreeTier::User
        );
        assert_eq!(
            win.dir_tier(Path::new(r"\\?\a日本語\dir"), "dir", false),
            SubtreeTier::User
        );

        let mac = PriorityContext::with_policy(
            Some(Path::new("/Users/alice")),
            &[],
            PlatformPolicy::MacOs,
        );
        assert_eq!(root_tier(&mac, "/", true), SubtreeTier::User);
        assert_eq!(
            root_tier(&mac, "/Users/alice/Desktop", true),
            SubtreeTier::SystemHidden
        );
    }

    #[test]
    fn windows_home_inside_temp_does_not_demote_children() {
        let home = Path::new(r"C:\Users\runner\AppData\Local\Temp\fixture");
        let win = PriorityContext::with_policy(Some(home), &[], PlatformPolicy::Windows);
        assert_eq!(
            root_tier(
                &win,
                r"C:\Users\runner\AppData\Local\Temp\fixture\Desktop",
                false
            ),
            SubtreeTier::CuratedRoot
        );
        assert_eq!(
            win.dir_tier(
                Path::new(r"C:\Users\runner\AppData\Local\Temp\fixture\projects"),
                "projects",
                false
            ),
            SubtreeTier::User
        );
        assert_eq!(
            win.dir_tier(
                Path::new(r"C:\Users\runner\AppData\Local\Temp\fixture\AppData\Local\Temp"),
                "Temp",
                false
            ),
            SubtreeTier::BlackHole
        );
        assert_eq!(
            win.dir_tier(Path::new(r"C:\Users\bob\AppData\Roaming"), "Roaming", false),
            SubtreeTier::BlackHole
        );
    }

    #[test]
    fn windows_short_home_alias_uses_canonical_boundary_for_demotion() {
        let home = Path::new(r"C:\Users\RUNNER~1\AppData\Local\Temp\fixture");
        let resolved = Path::new(r"\\?\C:\Users\Long Runner\AppData\Local\Temp\fixture");
        let win = PriorityContext::with_policy(Some(home), &[], PlatformPolicy::Windows)
            .with_resolved_home(Some(resolved));
        for (relative, expected) in [
            ("Desktop", SubtreeTier::CuratedRoot),
            ("projects", SubtreeTier::User),
            (r"AppData\Local\Temp", SubtreeTier::BlackHole),
            (r"node_modules\package", SubtreeTier::BlackHole),
        ] {
            assert_eq!(
                win.root_tier(&home.join(relative), &resolved.join(relative), false),
                expected,
                "{relative}"
            );
        }
        assert_eq!(
            win.root_tier(
                &home.join("Desktop"),
                Path::new(r"\\?\C:\Users\Long Runner\AppData\Local\Temp\outside"),
                false,
            ),
            SubtreeTier::BlackHole
        );
    }
}
