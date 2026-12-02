#![forbid(unsafe_code)]
use std::collections::{BinaryHeap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::SystemTime;
mod discovery_cache;
#[cfg(any(target_os = "macos", all(test, unix)))]
mod folder_hints;
#[cfg(target_os = "macos")]
mod macos_roots;
mod mount;
mod priority;
pub use discovery_cache::DiscoveryCache;
use discovery_cache::DiscoveryHints;
#[cfg(any(target_os = "macos", all(test, unix)))]
pub use folder_hints::FolderHints;
#[cfg(any(target_os = "macos", all(test, unix)))]
use folder_hints::ScopedFolderHints;
#[cfg(target_os = "macos")]
use macos_roots::{MusicExclusion, RootPolicy};
use priority::Priority;
#[cfg(any(windows, test))]
mod windows_startup;
pub use drill_query::{matches, MatchKind, SearchQuery};
#[cfg(windows)]
pub use windows_startup::WindowsSearch;

#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
    pub is_dir: bool,
}

// The platform root files are embedded, so running a binary from another directory works.
pub fn default_roots() -> Vec<PathBuf> {
    default_roots_with_cancel(&AtomicBool::new(false))
}

#[cfg(not(target_os = "macos"))]
fn search_home() -> PathBuf {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Discovers platform roots, checking cancellation between filesystem operations.
pub fn default_roots_with_cancel(cancel: &AtomicBool) -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    let Some((home, policy)) = RootPolicy::default().automatic_search_home(cancel) else {
        return Vec::new();
    };
    #[cfg(not(target_os = "macos"))]
    let home = search_home();
    discover_roots(
        cancel,
        &home,
        #[cfg(target_os = "macos")]
        policy,
    )
}

fn discover_roots(
    cancel: &AtomicBool,
    home: &Path,
    #[cfg(target_os = "macos")] policy: RootPolicy,
) -> Vec<PathBuf> {
    let config = if cfg!(target_os = "windows") {
        include_str!("../../../src/assets/roots_windows.txt")
    } else if cfg!(target_os = "macos") {
        include_str!("../../../src/assets/roots_mac.txt")
    } else {
        include_str!("../../../src/assets/roots_linux.txt")
    };
    discover_config_roots(
        config,
        cancel,
        home,
        #[cfg(target_os = "macos")]
        policy,
    )
}

fn discover_config_roots(
    config: &str,
    cancel: &AtomicBool,
    home: &Path,
    #[cfg(target_os = "macos")] policy: RootPolicy,
) -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    let candidate_is_dir = |path: &Path| policy.resolve_directory(path, cancel).is_some();
    #[cfg(not(target_os = "macos"))]
    let candidate_is_dir = Path::is_dir;

    let mut roots = Vec::new();
    for line in config
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Some(expanded) = expand_root_line(line, home, |key| std::env::var(key).ok()) else {
            continue;
        };
        let candidates: Vec<PathBuf> = if let Some(suffix) = expanded.strip_prefix("*:") {
            ('C'..='Z')
                .map(|drive| PathBuf::from(format!("{drive}:{suffix}")))
                .collect()
        } else {
            vec![PathBuf::from(expanded)]
        };
        for path in candidates {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let path_text = path.to_string_lossy();
            if let Some(prefix) = path_text.strip_suffix('*') {
                let directory_wildcard = prefix.ends_with('/') || prefix.ends_with('\\');
                let parent = if directory_wildcard {
                    Path::new(prefix)
                } else {
                    Path::new(prefix).parent().unwrap_or(Path::new(prefix))
                };
                let name_prefix = if directory_wildcard {
                    "".into()
                } else {
                    Path::new(prefix)
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                };
                #[cfg(target_os = "macos")]
                let Some(resolved_parent) = policy.resolve_directory(parent, cancel) else {
                    continue;
                };
                #[cfg(target_os = "macos")]
                let entries = fs::read_dir(resolved_parent);
                #[cfg(not(target_os = "macos"))]
                let entries = fs::read_dir(parent);
                if let Ok(entries) = entries {
                    roots.extend(
                        entries
                            .flatten()
                            .take_while(|_| !cancel.load(Ordering::Relaxed))
                            .filter_map(|entry| {
                                let name = entry.file_name();
                                if !name.to_string_lossy().starts_with(name_prefix.as_ref()) {
                                    return None;
                                }
                                let candidate = parent.join(name);
                                candidate_is_dir(&candidate).then_some(candidate)
                            }),
                    );
                }
            } else if candidate_is_dir(&path) {
                roots.push(path);
            }
        }
    }
    #[cfg(target_os = "linux")]
    if !cancel.load(Ordering::Relaxed) {
        let candidates = desktop_roots(
            home,
            std::env::var_os("XDG_DATA_HOME").as_deref(),
            std::env::var_os("XDG_DATA_DIRS").as_deref(),
        );
        roots.extend(
            candidates
                .into_iter()
                .take_while(|_| !cancel.load(Ordering::Relaxed))
                .filter(|dir| dir.is_dir()),
        );
    }
    if roots.is_empty() && !cancel.load(Ordering::Relaxed) {
        #[cfg(target_os = "macos")]
        if candidate_is_dir(home) {
            roots.push(home.to_owned());
        }
        #[cfg(not(target_os = "macos"))]
        roots.push(home.to_owned());
    }
    roots.sort();
    roots.dedup();
    roots
}

/// Expands leading `~` (`~`, `~/`, or `~\`) and `%NAME%` placeholders (`[A-Za-z_][A-Za-z0-9_]*`).
///
/// Any syntactically valid `%NAME%` identifier that is unset or empty causes `expand_root_line`
/// to return `None` so callers skip the line rather than probing a literal `%NAME%` directory.
fn expand_root_line(
    line: &str,
    home: &Path,
    lookup: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    let mut out = String::with_capacity(line.len());
    let rest = if let Some(after_tilde) = line
        .strip_prefix('~')
        .filter(|rest| rest.is_empty() || rest.starts_with(['/', '\\']))
    {
        out.push_str(&home.to_string_lossy());
        after_tilde
    } else {
        line
    };
    let mut cursor = 0;
    while let Some(rel_start) = rest[cursor..].find('%') {
        let start = cursor + rel_start;
        out.push_str(&rest[cursor..start]);
        let after_open = start + 1;
        if let Some(rel_end) = rest[after_open..].find('%') {
            let end = after_open + rel_end;
            let key = &rest[after_open..end];
            if is_env_placeholder(key) {
                let value = lookup(key).filter(|v| !v.is_empty())?;
                out.push_str(&value);
                cursor = end + 1;
                continue;
            }
        }
        out.push('%');
        cursor = after_open;
    }
    out.push_str(&rest[cursor..]);
    Some(out)
}

fn is_env_placeholder(key: &str) -> bool {
    let mut bytes = key.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

#[cfg(target_os = "linux")]
fn desktop_roots(
    home: &Path,
    data_home: Option<&std::ffi::OsStr>,
    data_dirs: Option<&std::ffi::OsStr>,
) -> Vec<PathBuf> {
    let user_dir = data_home
        .map(Path::new)
        .filter(|dir| dir.is_absolute())
        .map(Path::to_owned)
        .unwrap_or_else(|| home.join(".local/share"));
    let system_dirs = data_dirs
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or(std::ffi::OsStr::new("/usr/local/share:/usr/share"));
    std::iter::once(user_dir)
        .chain(std::env::split_paths(system_dirs).filter(|dir| dir.is_absolute()))
        .map(|dir| dir.join("applications"))
        .collect()
}

mod file_filter;
pub use file_filter::FileFilter;

impl FileFilter {
    fn accepts(self, path: &Path, kind: fs::FileType) -> bool {
        self.accepts_extension(
            path.extension().unwrap_or_default(),
            kind.is_dir(),
            kind.is_file(),
        )
    }
}

fn dir_metadata(metadata: Option<&fs::Metadata>) -> (bool, u64) {
    #[cfg(windows)]
    let system_attribute = {
        use std::os::windows::fs::MetadataExt;
        metadata.is_some_and(|m| m.file_attributes() & 0x6 != 0)
    };
    #[cfg(not(windows))]
    let system_attribute = false;
    let modified = metadata
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    (system_attribute, modified)
}

// Resolve the containing directory so overlapping roots agree, while keeping a
// distinct directory entry for links to the same file.
fn entry_key(path: &Path) -> Option<PathBuf> {
    Some(
        fs::canonicalize(path.parent()?)
            .ok()?
            .join(path.file_name()?),
    )
}

struct PreviewPaths {
    filename: String,
    rank: MatchKind,
    state: Mutex<PreviewState>,
}

// Track a bounded window of ordinary hits for the probed filename while system
// lookups are outstanding. After 32 distinct hits, only the walk sends new ones.
#[derive(Default)]
struct PreviewState {
    early: HashSet<PathBuf>,
    walked: HashSet<PathBuf>,
    finished: bool,
}
impl PreviewPaths {
    fn admit_walk(&self, rank: MatchKind, name: &str, path: &Path) -> bool {
        if rank != self.rank || !drill_query::equivalent_filenames(name, &self.filename) {
            return true;
        }
        {
            let state = self.state.lock().unwrap();
            if state.finished && state.early.is_empty() {
                return true;
            }
        }
        let Some(key) = entry_key(path) else {
            return true;
        };
        let mut state = self.state.lock().unwrap();
        let already_sent = state.early.remove(&key);
        if !state.finished {
            state.walked.insert(key);
            if state.walked.len() >= 32 {
                state.finished = true;
                state.walked.clear();
            }
        }
        !already_sent
    }
}

#[derive(Eq, Ord, PartialEq, PartialOrd)]
struct QueuedDir {
    discovery_hint: Option<std::cmp::Reverse<MatchKind>>,
    // Keep the existing tier ahead of the optional folder ordering.
    #[cfg(any(target_os = "macos", all(test, unix)))]
    folder_priority: std::cmp::Reverse<(priority::SubtreeTier, usize)>,
    rank: Priority,
    canonical: PathBuf,
    #[cfg(target_os = "macos")]
    exclude_music_from: Option<MusicExclusion>,
    #[cfg(target_os = "macos")]
    automatic_root: bool,
}

impl QueuedDir {
    fn new(rank: Priority, canonical: PathBuf) -> Self {
        Self {
            discovery_hint: None,
            #[cfg(any(target_os = "macos", all(test, unix)))]
            folder_priority: std::cmp::Reverse(((rank.0).0, usize::MAX)),
            rank,
            canonical,
            #[cfg(target_os = "macos")]
            exclude_music_from: None,
            #[cfg(target_os = "macos")]
            automatic_root: false,
        }
    }

    fn with_discovery_hint(mut self, hints: Option<&DiscoveryHints>) -> Self {
        self.discovery_hint = hints.and_then(|hints| hints.rank(&(self.rank.0).4));
        self
    }

    #[cfg(any(target_os = "macos", all(test, unix)))]
    fn with_folder_hint(mut self, hints: Option<&ScopedFolderHints>) -> Self {
        let (tier, position) = &mut self.folder_priority.0;
        if let Some(ordinal) = hints.and_then(|hints| hints.ordinal(&self.canonical, *tier)) {
            *position = ordinal;
        }
        self
    }

    #[cfg(target_os = "macos")]
    fn with_root_policy(
        self,
        automatic_root: bool,
        exclude_music_from: Option<MusicExclusion>,
    ) -> Self {
        Self {
            automatic_root,
            exclude_music_from,
            ..self
        }
    }
}

struct Work {
    local_queue: BinaryHeap<QueuedDir>,
    external_queue: BinaryHeap<QueuedDir>,
    outstanding: usize,
    external_active: usize,
    max_external: usize,
    visited: HashSet<PathBuf>,
    #[cfg(test)]
    peak_external_active: usize,
}

impl Work {
    fn new(
        local_queue: BinaryHeap<QueuedDir>,
        external_queue: BinaryHeap<QueuedDir>,
        visited: HashSet<PathBuf>,
        worker_count: usize,
    ) -> Self {
        let outstanding = local_queue.len() + external_queue.len();
        let max_external = worker_count.clamp(1, 2);
        Self {
            local_queue,
            external_queue,
            outstanding,
            external_active: 0,
            max_external,
            visited,
            #[cfg(test)]
            peak_external_active: 0,
        }
    }

    fn try_pop(&mut self) -> Option<(QueuedDir, bool)> {
        if let Some(dir) = self.local_queue.pop() {
            return Some((dir, false));
        }
        if self.external_active < self.max_external {
            if let Some(dir) = self.external_queue.pop() {
                self.external_active += 1;
                #[cfg(test)]
                {
                    self.peak_external_active = self.peak_external_active.max(self.external_active);
                }
                return Some((dir, true));
            }
        }
        None
    }

    fn push_dir(&mut self, dir: QueuedDir, is_external: bool, cv: &Condvar) -> bool {
        if !self.visited.insert(dir.canonical.clone()) {
            return false;
        }
        if is_external {
            self.external_queue.push(dir);
        } else {
            self.local_queue.push(dir);
        }
        self.outstanding += 1;
        if !is_external || self.external_active < self.max_external {
            cv.notify_one();
        }
        true
    }

    fn finish_dir(&mut self, is_external: bool, cv: &Condvar) {
        self.outstanding -= 1;
        if is_external {
            self.external_active -= 1;
            if !self.external_queue.is_empty() && self.external_active < self.max_external {
                cv.notify_one();
            }
        }
        if self.outstanding == 0 {
            cv.notify_all();
        }
    }
}

// Pause only at cancellation-safe points, without holding the directory queue lock.
fn wait_while_paused(paused: &AtomicBool, cancel: &AtomicBool, work: &(Mutex<Work>, Condvar)) {
    if paused.load(Ordering::Relaxed) {
        let guard = work.0.lock().unwrap();
        drop(
            work.1
                .wait_while(guard, |_| {
                    paused.load(Ordering::Relaxed) && !cancel.load(Ordering::Relaxed)
                })
                .unwrap(),
        );
    }
}

const DIRECTORY_BATCH_SIZE: usize = 32;

enum ScanError {
    Cancelled,
    Disconnected,
}

struct ScanContext<'a> {
    query: &'a SearchQuery,
    filter: FileFilter,
    #[cfg(target_os = "macos")]
    root_policy: RootPolicy,
    previews: Option<&'a PreviewPaths>,
    discovery_sample: Option<&'a DiscoveryCache>,
    discovery_hints: Option<&'a DiscoveryHints>,
    #[cfg(any(target_os = "macos", all(test, unix)))]
    folder_hints: Option<&'a ScopedFolderHints>,
    tx: &'a mpsc::SyncSender<(MatchKind, Entry)>,
    paused: &'a AtomicBool,
    cancel: &'a AtomicBool,
    work: &'a (Mutex<Work>, Condvar),
    priority_context: &'a priority::PriorityContext,
    is_external_mount: fn(&Path) -> bool,
}

impl ScanContext<'_> {
    fn publish_dirs(&self, pending: &mut Vec<(QueuedDir, bool)>) -> bool {
        if pending.is_empty() {
            return false;
        }
        let (lock, cv) = self.work;
        let mut state = lock.lock().unwrap();
        if self.cancel.load(Ordering::Relaxed) {
            return false;
        }
        let mut published = false;
        for (dir, is_external) in pending.drain(..) {
            published |= state.push_dir(dir, is_external, cv);
        }
        published
    }

    fn send_hit(
        &self,
        mut hit: (MatchKind, Entry),
        pending: &mut Vec<(QueuedDir, bool)>,
    ) -> Result<(), ScanError> {
        loop {
            wait_while_paused(self.paused, self.cancel, self.work);
            if self.cancel.load(Ordering::Relaxed) {
                return Err(ScanError::Cancelled);
            }
            match self.tx.try_send(hit) {
                Ok(()) => return Ok(()),
                Err(mpsc::TrySendError::Full(returned)) => {
                    self.publish_dirs(pending);
                    hit = returned;
                    thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(mpsc::TrySendError::Disconnected(_)) => return Err(ScanError::Disconnected),
            }
        }
    }

    fn scan_directory(&self, queued: QueuedDir, is_external: bool) -> Result<(), ScanError> {
        let std::cmp::Reverse((parent_tier, _, _, _, dir)) = queued.rank;
        #[cfg(windows)]
        let entries = fs::read_dir(&dir);
        #[cfg(not(windows))]
        // Keep canonical keys tied to the directory being scanned if an explicit root
        // symlink is retargeted. A shorter display path can still work if this path
        // exceeds the operating system's pathname limit.
        let entries = fs::read_dir(&queued.canonical).or_else(|error| {
            #[cfg(target_os = "macos")]
            if queued.automatic_root {
                return Err(error);
            }
            if queued.canonical == dir || self.cancel.load(Ordering::Relaxed) {
                Err(error)
            } else {
                fs::read_dir(&dir)
            }
        });
        let Ok(entries) = entries else {
            return Ok(());
        };
        let match_path = self.query.matches_path();
        let mut pending = Vec::new();
        let mut published_child = false;
        for (index, item) in entries.enumerate() {
            wait_while_paused(self.paused, self.cancel, self.work);
            if self.cancel.load(Ordering::Relaxed) {
                return Err(ScanError::Cancelled);
            }
            // Count all entries, so sparse child directories still reach waiting workers.
            if index % DIRECTORY_BATCH_SIZE == 0 {
                self.publish_dirs(&mut pending);
            }
            let Ok(item) = item else { continue };
            let file_name = item.file_name();
            #[cfg(target_os = "macos")]
            if queued
                .exclude_music_from
                .is_some_and(|exclusion| exclusion.excludes(&queued.canonical, &file_name))
            {
                continue;
            }
            let Ok(kind) = item.file_type() else { continue };
            let relative_path = Path::new(&file_name);
            let accepted = self.filter.accepts(relative_path, kind);
            let is_subdir = kind.is_dir()
                && !kind.is_symlink()
                && !(self.filter == FileFilter::MacBundles && accepted);
            #[cfg(target_os = "macos")]
            let is_subdir = is_subdir && !self.root_policy.prunes_photos_library(&file_name);
            if !accepted && !is_subdir {
                continue;
            }

            let name = file_name.to_string_lossy();
            let dir_info = is_subdir.then(|| item.metadata().ok()).flatten();
            let mut path = if is_subdir {
                let path = dir.join(&file_name);
                // Keep Windows' filesystem-resolved path and spelling for aliases and mount detection.
                #[cfg(windows)]
                let canonical = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                #[cfg(not(windows))]
                let canonical = queued.canonical.join(&file_name);
                let child_external = is_external || (self.is_external_mount)(&canonical);
                let (system_attribute, modified) = dir_metadata(dir_info.as_ref());
                let tier =
                    self.priority_context
                        .child_tier(parent_tier, &path, &name, system_attribute);
                let rank = priority::rank_dir(path.clone(), tier, modified);
                let child =
                    QueuedDir::new(rank, canonical).with_discovery_hint(self.discovery_hints);
                #[cfg(any(target_os = "macos", all(test, unix)))]
                let child = child.with_folder_hint(self.folder_hints);
                #[cfg(target_os = "macos")]
                let child =
                    child.with_root_policy(queued.automatic_root, queued.exclude_music_from);
                pending.push((child, child_external));
                if !published_child {
                    published_child = self.publish_dirs(&mut pending);
                }
                Some(path)
            } else {
                None
            };
            if !accepted {
                continue;
            }
            let rank = if self.filter != FileFilter::All
                && relative_path
                    .file_stem()
                    .is_some_and(|stem| self.query.exact_stem(&stem.to_string_lossy()))
            {
                Some(MatchKind::Exact)
            } else if match_path {
                let full_path = path.get_or_insert_with(|| dir.join(&file_name));
                self.query.classify_path(&full_path.to_string_lossy())
            } else {
                self.query.classify(&name)
            };
            let Some(rank) = rank else { continue };
            let path = path.unwrap_or_else(|| dir.join(&file_name));
            if let Some(sample) = self.discovery_sample {
                sample.record(&path);
            }
            if self
                .previews
                .is_some_and(|p| !p.admit_walk(rank, &name, &path))
            {
                continue;
            }
            let metadata = if is_subdir {
                dir_info
            } else {
                item.metadata().ok()
            };
            let entry = Entry {
                path,
                name: name.into_owned(),
                size: metadata.as_ref().map(|m| m.len()),
                modified: metadata.and_then(|m| m.modified().ok()),
                is_dir: kind.is_dir(),
            };
            self.send_hit((rank, entry), &mut pending)?;
        }
        self.publish_dirs(&mut pending);
        Ok(())
    }
}

struct SearchConfig {
    discovery_cache: Option<DiscoveryCache>,
    #[cfg(any(target_os = "macos", all(test, unix)))]
    folder_hints: Option<FolderHints>,
    priority_context: Arc<priority::PriorityContext>,
    worker_count: usize,
    is_external_mount: fn(&Path) -> bool,
    #[cfg(target_os = "macos")]
    root_policy: RootPolicy,
    #[cfg(target_os = "macos")]
    explicit_root_count: usize,
}

impl SearchConfig {
    fn from_env() -> Self {
        Self {
            discovery_cache: None,
            #[cfg(any(target_os = "macos", all(test, unix)))]
            folder_hints: None,
            priority_context: Arc::new(priority::PriorityContext::from_env()),
            worker_count: thread::available_parallelism()
                .map_or(4, |v| v.get())
                .clamp(1, 16),
            is_external_mount: mount::is_external_mount,
            #[cfg(target_os = "macos")]
            root_policy: RootPolicy::default(),
            #[cfg(target_os = "macos")]
            explicit_root_count: usize::MAX,
        }
    }
}

pub struct Search {
    receiver: mpsc::Receiver<(MatchKind, Entry)>,
    paused: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    work: Arc<(Mutex<Work>, Condvar)>,
    workers: Vec<JoinHandle<()>>,
}
impl Search {
    pub fn start(query: String, roots: Vec<PathBuf>) -> Self {
        Self::start_with_cancel(query, roots, Arc::new(AtomicBool::new(false)))
    }

    /// Cancels startup when the token is set. After startup, call `stop` instead.
    /// An in-flight filesystem call may finish before startup stops.
    pub fn start_with_cancel(
        query: String,
        roots: Vec<PathBuf>,
        startup_cancel: Arc<AtomicBool>,
    ) -> Self {
        Self::start_prepared_with_cancel(SearchQuery::parse(&query), roots, startup_cancel)
    }

    pub fn start_prepared_with_cancel(
        query: SearchQuery,
        roots: Vec<PathBuf>,
        startup_cancel: Arc<AtomicBool>,
    ) -> Self {
        Self::start_filtered(query, roots, startup_cancel, FileFilter::All)
    }

    pub fn start_filtered(
        query: SearchQuery,
        roots: Vec<PathBuf>,
        startup_cancel: Arc<AtomicBool>,
        filter: FileFilter,
    ) -> Self {
        Self::start_filtered_cached(query, roots, startup_cancel, filter, None)
    }

    pub fn start_filtered_cached(
        query: SearchQuery,
        roots: Vec<PathBuf>,
        startup_cancel: Arc<AtomicBool>,
        filter: FileFilter,
        cache: Option<DiscoveryCache>,
    ) -> Self {
        Self::start_remaining(query, roots, startup_cancel, filter, None, cache)
    }

    /// Starts a search of explicit macOS roots with the Photos library setting.
    #[cfg(target_os = "macos")]
    pub fn start_filtered_with_photos(
        query: SearchQuery,
        roots: Vec<PathBuf>,
        startup_cancel: Arc<AtomicBool>,
        filter: FileFilter,
        cache: Option<DiscoveryCache>,
        search_inside_photos_libraries: bool,
    ) -> Self {
        Self::start_filtered_with_folder_hints(
            query,
            roots,
            startup_cancel,
            filter,
            cache,
            search_inside_photos_libraries,
            None,
        )
    }

    /// Starts an explicit macOS search with optional scheduling hints relative to
    /// the first supplied root. Other queued directories use the usual priority.
    #[cfg(target_os = "macos")]
    pub fn start_filtered_with_folder_hints(
        query: SearchQuery,
        roots: Vec<PathBuf>,
        startup_cancel: Arc<AtomicBool>,
        filter: FileFilter,
        cache: Option<DiscoveryCache>,
        search_inside_photos_libraries: bool,
        folder_hints: Option<FolderHints>,
    ) -> Self {
        Self::start_with_config(
            query,
            roots,
            startup_cancel,
            filter,
            None,
            SearchConfig {
                discovery_cache: cache,
                folder_hints,
                root_policy: RootPolicy {
                    search_inside_photos_libraries,
                    ..RootPolicy::default()
                },
                ..SearchConfig::from_env()
            },
        )
    }

    /// Starts a search of the platform default roots and any user-selected roots.
    /// Automatic macOS traversal skips the current user's Music directory and Photos library contents.
    pub fn start_default_filtered(
        query: SearchQuery,
        additional_roots: Vec<PathBuf>,
        startup_cancel: Arc<AtomicBool>,
        filter: FileFilter,
    ) -> Self {
        Self::start_default_filtered_cached(query, additional_roots, startup_cancel, filter, None)
    }

    pub fn start_default_filtered_cached(
        query: SearchQuery,
        additional_roots: Vec<PathBuf>,
        startup_cancel: Arc<AtomicBool>,
        filter: FileFilter,
        cache: Option<DiscoveryCache>,
    ) -> Self {
        Self::start_default_with_config(
            query,
            additional_roots,
            startup_cancel,
            filter,
            SearchConfig {
                discovery_cache: cache,
                ..SearchConfig::from_env()
            },
        )
    }

    /// Starts a search of automatic and explicit macOS roots with the Photos library setting.
    #[cfg(target_os = "macos")]
    pub fn start_default_filtered_with_photos(
        query: SearchQuery,
        additional_roots: Vec<PathBuf>,
        startup_cancel: Arc<AtomicBool>,
        filter: FileFilter,
        cache: Option<DiscoveryCache>,
        search_inside_photos_libraries: bool,
    ) -> Self {
        Self::start_default_with_config(
            query,
            additional_roots,
            startup_cancel,
            filter,
            SearchConfig {
                discovery_cache: cache,
                root_policy: RootPolicy {
                    search_inside_photos_libraries,
                    ..RootPolicy::default()
                },
                ..SearchConfig::from_env()
            },
        )
    }

    fn start_default_with_config(
        query: SearchQuery,
        mut additional_roots: Vec<PathBuf>,
        startup_cancel: Arc<AtomicBool>,
        filter: FileFilter,
        config: SearchConfig,
    ) -> Self {
        #[cfg(target_os = "macos")]
        let Some((home, root_policy)) = config.root_policy.automatic_search_home(&startup_cancel) else {
            return Self::start_with_config(
                query,
                additional_roots,
                startup_cancel,
                filter,
                None,
                config,
            );
        };
        #[cfg(not(target_os = "macos"))]
        let home = search_home();
        #[cfg(target_os = "macos")]
        let config = SearchConfig {
            root_policy,
            explicit_root_count: additional_roots.len(),
            ..config
        };
        let defaults = discover_roots(
            &startup_cancel,
            &home,
            #[cfg(target_os = "macos")]
            config.root_policy,
        );
        // Queue user-selected roots first so an overlapping default root
        // cannot override their traversal policy.
        additional_roots.extend(defaults);
        Self::start_with_config(
            query,
            additional_roots,
            startup_cancel,
            filter,
            None,
            config,
        )
    }

    fn start_remaining(
        query: SearchQuery,
        roots: Vec<PathBuf>,
        startup_cancel: Arc<AtomicBool>,
        filter: FileFilter,
        previews: Option<Arc<PreviewPaths>>,
        cache: Option<DiscoveryCache>,
    ) -> Self {
        Self::start_with_config(
            query,
            roots,
            startup_cancel,
            filter,
            previews,
            SearchConfig {
                discovery_cache: cache,
                ..SearchConfig::from_env()
            },
        )
    }

    fn start_with_config(
        query: SearchQuery,
        roots: Vec<PathBuf>,
        startup_cancel: Arc<AtomicBool>,
        filter: FileFilter,
        previews: Option<Arc<PreviewPaths>>,
        config: SearchConfig,
    ) -> Self {
        let SearchConfig {
            discovery_cache,
            #[cfg(any(target_os = "macos", all(test, unix)))]
            folder_hints,
            priority_context,
            worker_count,
            is_external_mount,
            #[cfg(target_os = "macos")]
            root_policy,
            #[cfg(target_os = "macos")]
            mut explicit_root_count,
        } = config;
        let roots = if query.error().is_some() {
            Vec::new()
        } else {
            roots
        };
        let mut discovery_sample = None;
        let mut discovery_hints = None;
        if let Some(cache) =
            discovery_cache.filter(|_| filter == FileFilter::All && !roots.is_empty())
        {
            if query.is_empty() {
                discovery_sample = Some(cache);
            } else {
                let hints = cache.hints(&query, &startup_cancel);
                if !hints.is_empty() {
                    discovery_hints = Some(Arc::new(hints));
                }
            }
        }
        let query = Arc::new(query);
        let paused = Arc::new(AtomicBool::new(false));
        let (tx, receiver) = mpsc::sync_channel(512);
        let cancel = Arc::new(AtomicBool::new(false));
        let mut visited = HashSet::new();
        let mut local_queue = BinaryHeap::new();
        let mut external_queue = BinaryHeap::new();
        #[cfg(target_os = "macos")]
        let mut explicit_root_paths = HashSet::new();
        #[cfg(any(target_os = "macos", all(test, unix)))]
        let mut primary_folder_hints = folder_hints.filter(|_| filter == FileFilter::All);
        #[cfg(any(target_os = "macos", all(test, unix)))]
        let mut folder_hints = None;
        for path in roots {
            // Consume the hints even if their original root cannot be scanned.
            #[cfg(any(target_os = "macos", all(test, unix)))]
            let primary_hints = primary_folder_hints.take();
            #[cfg(target_os = "macos")]
            let automatic_root = {
                let automatic = explicit_root_count == 0;
                explicit_root_count = explicit_root_count.saturating_sub(1);
                automatic
            };
            if startup_cancel.load(Ordering::Relaxed) {
                break;
            }
            let path = if query.matches_path() && path.is_relative() {
                std::path::absolute(&path).unwrap_or(path)
            } else {
                path
            };
            #[cfg(target_os = "macos")]
            let resolved = if automatic_root {
                let Some(resolved) = root_policy.resolve_directory(&path, &startup_cancel) else {
                    continue;
                };
                resolved
            } else {
                path.clone()
            };
            #[cfg(not(target_os = "macos"))]
            let resolved = &path;
            let Ok(canonical) = fs::canonicalize(resolved) else {
                continue;
            };
            #[cfg(any(target_os = "macos", all(test, unix)))]
            if let Some(hints) = primary_hints {
                folder_hints = Some(Arc::new(hints.scope(canonical.clone())));
            }
            if !visited.insert(canonical.clone()) {
                continue;
            }
            let is_external = is_external_mount(&canonical);
            if startup_cancel.load(Ordering::Relaxed) {
                break;
            }
            #[cfg(target_os = "macos")]
            let metadata_path = if automatic_root { &canonical } else { &path };
            #[cfg(not(target_os = "macos"))]
            let metadata_path = &path;
            let (system_attribute, modified) =
                dir_metadata(fs::metadata(metadata_path).ok().as_ref());
            let tier = priority_context.root_tier(&path, &canonical, system_attribute);
            let queued = QueuedDir::new(priority::rank_dir(path, tier, modified), canonical)
                .with_discovery_hint(discovery_hints.as_deref());
            #[cfg(any(target_os = "macos", all(test, unix)))]
            let queued = queued.with_folder_hint(folder_hints.as_deref());
            #[cfg(target_os = "macos")]
            let queued = {
                // A prequeued default descendant can otherwise prevent an
                // explicit ancestor from reaching the same directory.
                let exclusion = if automatic_root {
                    root_policy.music.filter(|_| {
                        !queued
                            .canonical
                            .ancestors()
                            .any(|path| explicit_root_paths.contains(path))
                    })
                } else {
                    if root_policy.music.is_some() {
                        explicit_root_paths.insert(queued.canonical.clone());
                    }
                    None
                };
                queued.with_root_policy(automatic_root, exclusion)
            };
            if is_external {
                external_queue.push(queued);
            } else {
                local_queue.push(queued);
            }
        }
        let count = worker_count.max(1);
        let work_state = Work::new(local_queue, external_queue, visited, count);
        let outstanding = work_state.outstanding;
        let work = Arc::new((Mutex::new(work_state), Condvar::new()));
        let mut workers = Vec::new();
        for _ in 0..count {
            if outstanding == 0 || startup_cancel.load(Ordering::Relaxed) {
                break;
            }
            let (tx, cancel, work, query) =
                (tx.clone(), cancel.clone(), work.clone(), query.clone());
            let paused = paused.clone();
            let previews = previews.clone();
            let discovery_sample = discovery_sample.clone();
            let discovery_hints = discovery_hints.clone();
            #[cfg(any(target_os = "macos", all(test, unix)))]
            let folder_hints = folder_hints.clone();
            let priority_context = priority_context.clone();
            let startup_lifetime = startup_cancel.clone();
            workers.push(thread::spawn(move || {
                // A caller can use the startup token to track when detached
                // workers have finished, even after it has dropped Search.
                let _startup_lifetime = startup_lifetime;
                let ctx = ScanContext {
                    query: &query,
                    filter,
                    #[cfg(target_os = "macos")]
                    root_policy,
                    previews: previews.as_deref(),
                    discovery_sample: discovery_sample.as_ref(),
                    discovery_hints: discovery_hints.as_deref(),
                    #[cfg(any(target_os = "macos", all(test, unix)))]
                    folder_hints: folder_hints.as_deref(),
                    tx: &tx,
                    paused: &paused,
                    cancel: &cancel,
                    work: &work,
                    priority_context: &priority_context,
                    is_external_mount,
                };
                loop {
                    let (dir, is_external) = {
                        let (lock, cv) = &*work;
                        let mut state = lock.lock().unwrap();
                        loop {
                            if cancel.load(Ordering::Relaxed) || state.outstanding == 0 {
                                return;
                            }
                            if !paused.load(Ordering::Relaxed) {
                                if let Some(next) = state.try_pop() {
                                    break next;
                                }
                            }
                            state = cv.wait(state).unwrap();
                        }
                    };
                    let status = ctx.scan_directory(dir, is_external);
                    let (lock, cv) = &*work;
                    let mut state = lock.lock().unwrap();
                    if matches!(status, Err(ScanError::Disconnected)) {
                        cancel.store(true, Ordering::Relaxed);
                        cv.notify_all();
                    }
                    state.finish_dir(is_external, cv);
                    if status.is_err() {
                        return;
                    }
                }
            }));
        }
        let search = Self {
            receiver,
            paused,
            cancel,
            work,
            workers,
        };
        if startup_cancel.load(Ordering::Relaxed) {
            search.stop();
        }
        search
    }
    pub fn try_recv(&self) -> Result<Entry, mpsc::TryRecvError> {
        self.try_recv_hit().map(|(_, entry)| entry)
    }
    pub fn try_recv_hit(&self) -> Result<(MatchKind, Entry), mpsc::TryRecvError> {
        self.receiver.try_recv()
    }
    pub fn set_paused(&self, paused: bool) {
        let _guard = self.work.0.lock().unwrap();
        self.paused.store(paused, Ordering::Relaxed);
        if !paused {
            self.work.1.notify_all();
        }
    }
    pub fn pending(&self) -> usize {
        self.work.0.lock().unwrap().outstanding
    }
    pub fn done(&self) -> bool {
        self.workers.iter().all(JoinHandle::is_finished)
    }
    pub fn stop(&self) {
        let _guard = self.work.0.lock().unwrap();
        self.cancel.store(true, Ordering::Relaxed);
        self.work.1.notify_all();
    }
}
impl Drop for Search {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod test_directory;

#[cfg(test)]
mod tests {
    use super::test_directory::private_temp_dir;
    use super::*;
    #[test]
    fn invalid_patterns_never_start_a_walk_or_match_their_own_text() {
        for text in [
            "regex:",
            "glob:",
            "regex:(",
            "glob:bad[",
            "glob:{{{{{{{{{a,b}}}}}}}}}",
        ] {
            let query = SearchQuery::parse(text);
            assert!(query.error().is_some(), "{text}");
            assert_eq!(query.classify(text), None);
            let search = Search::start(text.into(), vec![std::env::temp_dir()]);
            assert!(search.done());
            assert_eq!(search.pending(), 0);
        }
    }

    #[test]
    fn app_filters_use_file_type_and_ignore_case_before_delivering_results() {
        let root = private_temp_dir();
        for dir in ["Real.APP/Contents/Nested.app", "fake.exe"] {
            fs::create_dir_all(root.path().join(dir)).unwrap();
        }
        for file in ["fake.app", "Real.EXE", "Real.exe.bak"] {
            fs::write(root.path().join(file), []).unwrap();
        }
        for (filter, expected) in [
            (FileFilter::MacBundles, "Real.APP"),
            (FileFilter::WindowsExecutables, "Real.EXE"),
        ] {
            for (text, rank) in [
                ("", MatchKind::Partial),
                ("real", MatchKind::Exact),
                (expected, MatchKind::Exact),
                ("rea", MatchKind::Prefix),
                ("eal", MatchKind::Partial),
                ("real.*", MatchKind::Partial),
                ("regex:^real[.]", MatchKind::Partial),
            ] {
                let search = Search::start_filtered(
                    SearchQuery::parse(text),
                    vec![root.path().into()],
                    Arc::new(AtomicBool::new(false)),
                    filter,
                );
                let (kind, item) = search
                    .receiver
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .unwrap();
                assert_eq!((kind, item.name.as_str()), (rank, expected));
                assert!(matches!(
                    search
                        .receiver
                        .recv_timeout(std::time::Duration::from_secs(5)),
                    Err(mpsc::RecvTimeoutError::Disconnected)
                ));
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn desktop_files_follow_xdg_search_directories() {
        let dirs = desktop_roots(
            Path::new("/home/example"),
            Some("/user-data".as_ref()),
            Some("/first:relative:/second".as_ref()),
        );
        assert_eq!(
            dirs,
            [
                Path::new("/user-data/applications"),
                Path::new("/first/applications"),
                Path::new("/second/applications")
            ]
        );
        let defaults = desktop_roots(Path::new("/home/example"), None, Some("".as_ref()));
        assert!(defaults.contains(&PathBuf::from("/usr/share/applications")));
        assert!(defaults.contains(&PathBuf::from("/home/example/.local/share/applications")));
    }

    fn collect_entries(search: &Search) -> Vec<Entry> {
        let mut entries = Vec::new();
        loop {
            match search
                .receiver
                .recv_timeout(std::time::Duration::from_secs(5))
            {
                Ok((_, entry)) => entries.push(entry),
                Err(mpsc::RecvTimeoutError::Disconnected) => return entries,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    panic!("search did not complete within five seconds")
                }
            }
        }
    }

    fn collect_names(search: &Search) -> Vec<String> {
        collect_entries(search)
            .into_iter()
            .map(|entry| entry.name)
            .collect()
    }

    #[test]
    fn blank_discovery_prioritizes_a_live_match_and_searches_uncached_locations() {
        let directory = private_temp_dir();
        let root = directory.path();
        let ordinary = root.join("a-ordinary");
        let sampled = root.join("z-sampled/inner");
        fs::create_dir(&ordinary).unwrap();
        fs::create_dir_all(&sampled).unwrap();
        fs::write(sampled.join("needle"), b"old").unwrap();
        fs::write(sampled.join("needle-stale"), b"delete on next scan").unwrap();

        let start = |query, cache: Option<DiscoveryCache>| {
            Search::start_with_config(
                SearchQuery::parse(query),
                vec![root.to_path_buf()],
                Arc::new(AtomicBool::new(false)),
                FileFilter::All,
                None,
                SearchConfig {
                    discovery_cache: cache,
                    worker_count: 1,
                    is_external_mount: |_| false,
                    ..SearchConfig::from_env()
                },
            )
        };
        let cache = DiscoveryCache::default();
        assert_eq!(collect_entries(&start("", Some(cache.clone()))).len(), 5);
        fs::remove_file(sampled.join("needle-stale")).unwrap();
        fs::write(sampled.join("needle"), b"fresh file").unwrap();
        fs::write(ordinary.join("needle-new"), b"new path").unwrap();

        let uncached = collect_names(&start("needle", None));
        assert_eq!(uncached, ["needle-new", "needle"]);

        let cached = collect_entries(&start("needle", Some(cache)));
        let hits: Vec<_> = cached
            .iter()
            .map(|hit| (hit.name.as_str(), hit.size))
            .collect();
        assert_eq!(hits, [("needle", Some(10)), ("needle-new", Some(8))]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_automatic_home_uses_the_account_and_requires_a_directory() {
        const CASE: &str = "DRILL_TEST_MACOS_AUTOMATIC_HOME";
        match std::env::var(CASE).as_deref() {
            Ok("account") => {
                let cancel = AtomicBool::new(false);
                let (home, _) = RootPolicy::default()
                    .automatic_search_home(&cancel)
                    .unwrap();
                assert!(home.is_absolute());
                assert!(home.is_dir());
            }
            Ok("invalid") => {
                let cancel = Arc::new(AtomicBool::new(false));
                assert!(RootPolicy::default()
                    .automatic_search_home(&cancel)
                    .is_none());
                assert!(default_roots_with_cancel(&cancel).is_empty());

                let directory = private_temp_dir();
                fs::write(directory.path().join("explicit-marker"), []).unwrap();
                let search = Search::start_default_filtered(
                    SearchQuery::parse("explicit-marker"),
                    vec![directory.path().to_owned()],
                    cancel,
                    FileFilter::All,
                );
                assert_eq!(collect_names(&search), ["explicit-marker"]);
            }
            _ => {
                let directory = private_temp_dir();
                let file = directory.path().join("file");
                fs::write(&file, []).unwrap();
                let missing = directory.path().join("missing");
                for (case, home) in [
                    ("account", None),
                    ("account", Some(Path::new(""))),
                    ("invalid", Some(Path::new("."))),
                    ("invalid", Some(missing.as_path())),
                    ("invalid", Some(file.as_path())),
                ] {
                    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
                    child
                        .args([
                            "--exact",
                            "tests::macos_automatic_home_uses_the_account_and_requires_a_directory",
                        ])
                        .env(CASE, case)
                        .env_remove("HOME");
                    if let Some(home) = home {
                        child.env("HOME", home);
                    }
                    let result = child.output().unwrap();
                    assert!(
                        result.status.success(),
                        "{}",
                        String::from_utf8_lossy(&result.stdout)
                    );
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_default_roots_do_not_probe_music_directly() {
        let roots = include_str!("../../../src/assets/roots_mac.txt");
        assert!(!roots
            .lines()
            .any(|line| line.trim().eq_ignore_ascii_case("~/Music")));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_automatic_roots_do_not_follow_symlinks_into_music() {
        use std::os::unix::fs::symlink;

        let directory = private_temp_dir();
        let root = directory.path();
        let home = root.join("Home");
        let volumes = root.join("Volumes");
        let music = home.join("mUsIc");
        fs::create_dir_all(music.join("Album")).unwrap();
        fs::create_dir_all(home.join("Project/Music")).unwrap();
        fs::create_dir(&volumes).unwrap();
        symlink("mUsIc", home.join("Documents")).unwrap();
        symlink(home.join("Documents/Album"), volumes.join("Recordings")).unwrap();
        symlink("../Home/Project/Music", volumes.join("ProjectMusic")).unwrap();
        symlink("Loop", volumes.join("Loop")).unwrap();
        fs::write(music.join("Album/private-marker"), []).unwrap();
        fs::write(home.join("Project/Music/public-marker"), []).unwrap();

        let cancel = Arc::new(AtomicBool::new(false));
        let exclusion = MusicExclusion::for_home(&home).unwrap();
        let config = format!("~/Documents\n~/Documents/*\n{}/*", volumes.display());
        let policy = RootPolicy {
            music: Some(exclusion),
            ..RootPolicy::default()
        };
        let roots = discover_config_roots(&config, &cancel, &home, policy);
        assert_eq!(roots, [volumes.join("ProjectMusic")]);

        let start = |roots, explicit_roots| {
            Search::start_with_config(
                SearchQuery::parse("marker"),
                roots,
                Arc::clone(&cancel),
                FileFilter::All,
                None,
                SearchConfig {
                    root_policy: policy,
                    explicit_root_count: explicit_roots,
                    ..SearchConfig::from_env()
                },
            )
        };
        let alias = volumes.join("Recordings");
        let search = start(vec![alias.clone(), roots[0].clone()], 0);
        assert_eq!(collect_names(&search), ["public-marker"]);
        let search = start(vec![alias], 1);
        assert_eq!(collect_names(&search), ["private-marker"]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_implicit_search_skips_music_but_keeps_user_selected_paths() {
        let directory = private_temp_dir();
        let root = directory.path();
        let users = root.join("Users");
        let home = users.join("example");
        let music = home.join("mUsIc");
        let project_music = home.join("Project/Music");
        for (dir, stem) in [(&music, "music-private"), (&project_music, "music-public")] {
            fs::create_dir_all(dir.join(format!("{stem}.app"))).unwrap();
        }
        let alias = root.join("DataUsers");
        std::os::unix::fs::symlink(&users, &alias).unwrap();
        let home_identity = MusicExclusion::for_home(&home).unwrap();
        assert!(MusicExclusion::for_home(&alias.join("example")) == Some(home_identity));

        let start = |mut roots: Vec<PathBuf>, filter| {
            let explicit_roots = roots.len();
            roots.push(alias.clone());
            Search::start_with_config(
                SearchQuery::parse("music"),
                roots,
                Arc::new(AtomicBool::new(false)),
                filter,
                None,
                SearchConfig {
                    root_policy: RootPolicy {
                        music: Some(home_identity),
                        ..RootPolicy::default()
                    },
                    explicit_root_count: explicit_roots,
                    ..SearchConfig::from_env()
                },
            )
        };
        let search = start(Vec::new(), FileFilter::All);
        let mut names = collect_names(&search);
        names.sort();
        assert_eq!(names, ["Music", "music-public.app"]);
        assert!(!search
            .work
            .0
            .lock()
            .unwrap()
            .visited
            .contains(&music.canonicalize().unwrap()));

        let search = start(Vec::new(), FileFilter::MacBundles);
        assert_eq!(collect_names(&search), ["music-public.app"]);
        for explicit in [root.to_owned(), users, music] {
            let search = start(vec![explicit], FileFilter::MacBundles);
            let mut names = collect_names(&search);
            names.sort();
            assert_eq!(names, ["music-private.app", "music-public.app"]);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_automatic_roots_apply_photos_policy_without_a_home_directory() {
        use std::os::unix::fs::symlink;

        let fixture = private_temp_dir();
        let root = fixture.path();
        let photos = root.join("Pictures.PhOtOsLiBrArY");
        let originals = photos.join("originals");
        let public = root.join("public");
        fs::create_dir_all(&originals).unwrap();
        fs::create_dir(&public).unwrap();
        symlink("Pictures.PhOtOsLiBrArY", root.join("relative-alias")).unwrap();
        symlink(root.join("relative-alias/originals"), root.join("alias")).unwrap();
        symlink(&public, root.join("alias.photoslibrary")).unwrap();

        let cancel = AtomicBool::new(false);
        let config = format!(
            "{}/*\n{}/*\n{}/*\n{}",
            root.display(),
            photos.display(),
            root.join("relative-alias").display(),
            originals.display(),
        );
        let missing_home = root.join("missing-home");
        fs::write(originals.join("private-marker"), []).unwrap();
        let policy = RootPolicy::default();
        assert_eq!(
            discover_config_roots(&config, &cancel, &missing_home, policy),
            [public]
        );
        assert!(discover_config_roots("", &cancel, &root.join("alias"), policy).is_empty());
        let search = Search::start_with_config(
            SearchQuery::parse("private-marker"),
            vec![root.join("alias")],
            Arc::new(AtomicBool::new(false)),
            FileFilter::All,
            None,
            SearchConfig {
                root_policy: policy,
                explicit_root_count: 0,
                ..SearchConfig::from_env()
            },
        );
        assert!(collect_names(&search).is_empty());

        let include = RootPolicy {
            search_inside_photos_libraries: true,
            ..policy
        };
        let roots = discover_config_roots(&config, &cancel, &missing_home, include);
        for path in [
            photos,
            originals,
            root.join("alias"),
            root.join("alias.photoslibrary"),
        ] {
            assert!(roots.contains(&path), "{}", path.display());
        }
        assert_eq!(
            discover_config_roots("", &cancel, &root.join("alias"), include),
            [root.join("alias")]
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_search_prunes_photos_contents_and_uses_live_results_after_an_opt_in() {
        let fixture = private_temp_dir();
        let root = fixture.path();
        let photos = root.join("marker-library.PhOtOsLiBrArY");
        let originals = photos.join("originals");
        let alias = root.join("originals-alias");
        fs::create_dir_all(originals.join("marker-private.app")).unwrap();
        fs::create_dir(root.join("marker-public.app")).unwrap();
        std::os::unix::fs::symlink(&originals, &alias).unwrap();

        let cache = DiscoveryCache::default();
        let start = |query, roots, filter, include| {
            let search = Search::start_filtered_with_photos(
                SearchQuery::parse(query),
                roots,
                Arc::new(AtomicBool::new(false)),
                filter,
                Some(cache.clone()),
                include,
            );
            let mut names = collect_names(&search);
            names.sort();
            names
        };
        assert!(start("", vec![root.to_owned()], FileFilter::All, true)
            .iter()
            .any(|name| name == "marker-private.app"));
        assert_eq!(
            start("marker", vec![root.to_owned()], FileFilter::All, false),
            ["marker-library.PhOtOsLiBrArY", "marker-public.app"]
        );
        assert_eq!(
            start(
                "marker",
                vec![root.to_owned()],
                FileFilter::MacBundles,
                false
            ),
            ["marker-public.app"]
        );
        assert_eq!(
            start(
                "marker",
                vec![root.to_owned()],
                FileFilter::MacBundles,
                true
            ),
            ["marker-private.app", "marker-public.app"]
        );
        for explicit in [photos, originals, alias] {
            assert_eq!(
                start("marker", vec![explicit], FileFilter::All, false),
                ["marker-private.app"]
            );
        }
    }

    #[test]
    fn priorities_favor_curated_and_visible_user_directories() {
        let home = Path::new("/home/user");
        let desktop = Path::new("/home/user/Desktop");
        let vacanze = Path::new("/home/user/2026_vacanze");
        let node_modules = Path::new("/home/user/node_modules");
        let hidden_dir = Path::new("/home/user/.zzzzqxyz");
        let ctx = priority::PriorityContext::with_policy(
            Some(home),
            &[],
            priority::PlatformPolicy::Linux,
        );
        let curated_tier = ctx.root_tier(desktop, desktop, false);
        let visible_tier = ctx.dir_tier(vacanze, "2026_vacanze", false);
        let black_hole_tier = ctx.dir_tier(node_modules, "node_modules", false);
        let hidden_tier = ctx.dir_tier(hidden_dir, ".zzzzqxyz", false);
        assert_eq!(curated_tier, priority::SubtreeTier::CuratedRoot);
        assert_eq!(visible_tier, priority::SubtreeTier::User);
        assert_eq!(black_hole_tier, priority::SubtreeTier::BlackHole);
        assert_eq!(hidden_tier, priority::SubtreeTier::SystemHidden);

        let curated = priority::rank_dir(desktop.to_path_buf(), curated_tier, 0);
        let visible = priority::rank_dir(vacanze.to_path_buf(), visible_tier, 0);
        let black_hole = priority::rank_dir(node_modules.to_path_buf(), black_hole_tier, 1_000);
        let hidden = priority::rank_dir(hidden_dir.to_path_buf(), hidden_tier, 1_000);
        assert!(curated > visible);
        assert!(visible > black_hole);
        assert!(black_hole > hidden);
    }

    fn collect_priority_fixture_names(root: &Path, search_roots: &[&str]) -> Vec<String> {
        let ctx = Arc::new(priority::PriorityContext::with_native_home(Some(root), &[]));
        collect_names(&Search::start_with_config(
            SearchQuery::parse("needle"),
            search_roots.iter().map(|path| root.join(path)).collect(),
            Arc::new(AtomicBool::new(false)),
            FileFilter::All,
            None,
            SearchConfig {
                priority_context: ctx,
                worker_count: 1,
                is_external_mount: mount::is_external_mount,
                ..SearchConfig::from_env()
            },
        ))
    }

    #[cfg(unix)]
    #[test]
    fn folder_hints_reorder_visible_directories_without_changing_matches() {
        let directory = test_directory::private_temp_dir_in(Path::new("/tmp"));
        let root = directory.path();
        for dir in ["a", "medium", "longest/nested", ".hidden"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        for file in [
            "a/needle",
            "medium/needle-prefix",
            "longest/nested/has-needle",
            ".hidden/needle-hidden",
            "longest/nested/unrelated",
        ] {
            fs::write(root.join(file), []).unwrap();
        }
        let collect = |folder_hints| {
            let search = Search::start_with_config(
                SearchQuery::parse("needle"),
                vec![root.to_path_buf()],
                Arc::new(AtomicBool::new(false)),
                FileFilter::All,
                None,
                SearchConfig {
                    folder_hints,
                    worker_count: 1,
                    ..SearchConfig::from_env()
                },
            );
            let mut hits = Vec::new();
            loop {
                match search
                    .receiver
                    .recv_timeout(std::time::Duration::from_secs(5))
                {
                    Ok((rank, entry)) => hits.push((entry.name, rank)),
                    Err(mpsc::RecvTimeoutError::Disconnected) => return hits,
                    Err(error) => panic!("search did not finish: {error}"),
                }
            }
        };
        let ordinary = collect(None);
        assert_eq!(
            ordinary,
            [
                ("needle".into(), MatchKind::Exact),
                ("needle-prefix".into(), MatchKind::Prefix),
                ("has-needle".into(), MatchKind::Partial),
                ("needle-hidden".into(), MatchKind::Prefix),
            ]
        );
        let hints = FolderHints::from_bytes(b".hidden\0longest/nested\0medium\0longest\0");
        let hinted = collect(hints);
        assert_eq!(
            hinted,
            [
                ordinary[2].clone(),
                ordinary[1].clone(),
                ordinary[0].clone(),
                ordinary[3].clone(),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_missing_primary_root_does_not_transfer_folder_hints() {
        let directory = test_directory::private_temp_dir_in(Path::new("/tmp"));
        let root = directory.path();
        for (dir, file) in [("a", "needle-first"), ("longer", "needle-last")] {
            fs::create_dir(root.join(dir)).unwrap();
            fs::write(root.join(dir).join(file), []).unwrap();
        }
        let search = Search::start_with_config(
            SearchQuery::parse("needle"),
            vec![root.join("missing"), root.to_path_buf()],
            Arc::new(AtomicBool::new(false)),
            FileFilter::All,
            None,
            SearchConfig {
                folder_hints: FolderHints::from_bytes(b"longer\0"),
                worker_count: 1,
                ..SearchConfig::from_env()
            },
        );
        assert_eq!(collect_names(&search), ["needle-first", "needle-last"]);
    }

    #[test]
    fn search_threads_root_and_inherited_child_tiers_into_visit_order() {
        let directory = private_temp_dir();
        let root = directory.path();
        for dir in [
            "Desktop/my-project/deep",
            "projects/sub/target",
            "projects/node_modules/chalk/source",
            "projects/Foo.app/Contents/Resources",
        ] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        for file in [
            "Desktop/my-project/deep/needle-curated.txt",
            "projects/sub/needle-visible.txt",
            "projects/sub/target/needle-target.txt",
            "projects/node_modules/chalk/source/needle-blackhole.txt",
            "projects/Foo.app/Contents/Resources/needle-hidden.txt",
        ] {
            fs::write(root.join(file), "x").unwrap();
        }
        let names = collect_priority_fixture_names(root, &["Desktop", "projects"]);
        assert_eq!(
            names,
            vec![
                "needle-curated.txt",
                "needle-visible.txt",
                "needle-target.txt",
                "needle-blackhole.txt",
                "needle-hidden.txt",
            ]
        );
    }

    #[test]
    fn parent_components_can_leave_a_demoted_tree_before_the_search_root() {
        let directory = private_temp_dir();
        let root = directory.path();
        fs::create_dir(root.join("node_modules")).unwrap();
        for file in [
            "Documents/needle-documents.txt",
            "projects/work/shared/notes/needle-projects.txt",
        ] {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "x").unwrap();
        }
        let names = collect_priority_fixture_names(
            root,
            &["projects/work/shared/notes", "node_modules/../Documents"],
        );
        assert_eq!(names, ["needle-documents.txt", "needle-projects.txt"]);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_roots_respect_resolved_demotion_and_display_spelled_curation() {
        let directory = private_temp_dir();
        let root = directory.path();
        for file in [
            "node_modules/needle-tooling.txt",
            "node_modules/dependency/needle-dependency.txt",
            "projects/visible/needle-projects.txt",
            "personal/needle-curated.txt",
        ] {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "x").unwrap();
        }
        for (target, link) in [
            ("node_modules", "tooling"),
            ("node_modules/dependency", "dependency"),
            ("personal", "Desktop"),
        ] {
            std::os::unix::fs::symlink(target, root.join(link)).unwrap();
        }
        let names = collect_priority_fixture_names(
            root,
            &["dependency", "projects/visible", "Desktop", "tooling"],
        );
        assert_eq!(
            names,
            [
                "needle-curated.txt",
                "needle-projects.txt",
                "needle-tooling.txt",
                "needle-dependency.txt",
            ]
        );
    }

    #[test]
    fn demoted_trees_remain_searchable() {
        let directory = private_temp_dir();
        let root = directory.path();
        for dir in [
            ".git/objects",
            "node_modules/chalk/source",
            "Foo.app/Contents/Resources",
            ".hidden",
        ] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        for file in [
            ".git/objects/needle-git.txt",
            "node_modules/chalk/source/needle-nm.txt",
            "Foo.app/Contents/Resources/needle-app.txt",
            ".hidden/needle-hidden.txt",
        ] {
            fs::write(root.join(file), "x").unwrap();
        }
        let names = collect_names(&Search::start("needle".into(), vec![root.to_path_buf()]));
        for expected in [
            "needle-git.txt",
            "needle-nm.txt",
            "needle-app.txt",
            "needle-hidden.txt",
        ] {
            assert!(names.contains(&expected.to_string()), "missing {expected}");
        }
    }
    fn wait_until_done(search: &Search) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !search.done() && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(search.done(), "search did not finish within five seconds");
    }

    fn assert_work_quiescent(search: &Search) {
        let work = search.work.0.lock().unwrap();
        assert_eq!(
            work.outstanding,
            work.local_queue.len() + work.external_queue.len()
        );
        assert_eq!(work.external_active, 0);
    }

    fn path_has_external_marker(path: &Path) -> bool {
        path.components()
            .any(|component| component.as_os_str() == "external_mount")
    }

    fn start_test_mount_search(root: &Path) -> Search {
        let worker_count = thread::available_parallelism()
            .map_or(4, |v| v.get())
            .clamp(1, 16);
        start_fixture_search(root, "match", worker_count, path_has_external_marker)
    }

    fn start_fixture_search(
        root: &Path,
        query: &str,
        worker_count: usize,
        is_external_mount: fn(&Path) -> bool,
    ) -> Search {
        Search::start_with_config(
            SearchQuery::parse(query),
            vec![root.to_path_buf()],
            Arc::new(AtomicBool::new(false)),
            FileFilter::All,
            None,
            SearchConfig {
                worker_count,
                is_external_mount,
                ..SearchConfig::from_env()
            },
        )
    }

    #[test]
    fn detached_scan_worker_retains_its_startup_token_while_blocked() {
        use std::time::Duration;

        const WAIT: Duration = Duration::from_secs(5);
        const CHILD: &str = "stall-in-lookup";
        type ScanGate = (mpsc::Sender<()>, mpsc::Receiver<()>);
        static GATE: Mutex<Option<ScanGate>> = Mutex::new(None);

        fn check_mount(path: &Path) -> bool {
            if path.ends_with(CHILD) {
                let (entered, blocked) = GATE.lock().unwrap().take().unwrap();
                entered.send(()).unwrap();
                let _ = blocked.recv();
            }
            false
        }

        let directory = private_temp_dir();
        fs::create_dir(directory.path().join(CHILD)).unwrap();
        let (entered, waiting) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        *GATE.lock().unwrap() = Some((entered, blocked));
        let token = Arc::new(AtomicBool::new(false));
        let lifetime = Arc::downgrade(&token);
        let mut search = Search::start_with_config(
            SearchQuery::parse("no-match"),
            vec![directory.path().to_path_buf()],
            token,
            FileFilter::All,
            None,
            SearchConfig {
                worker_count: 1,
                is_external_mount: check_mount,
                ..SearchConfig::from_env()
            },
        );
        waiting.recv_timeout(WAIT).unwrap();
        let (_, unused) = mpsc::sync_channel(0);
        let results = std::mem::replace(&mut search.receiver, unused);
        drop(search);
        assert!(lifetime.upgrade().is_some());

        drop(release);
        assert!(matches!(
            results.recv_timeout(WAIT),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
        assert!(lifetime.upgrade().is_none());
    }

    #[test]
    fn cancellation_completes_even_when_results_are_not_consumed() {
        let directory = private_temp_dir();
        let root = directory.path();
        for n in 0..700 {
            fs::write(root.join(format!("match-{n}")), "x").unwrap();
        }
        for paused in [false, true] {
            let search = Search::start("match".into(), vec![root.to_path_buf()]);
            if paused {
                search.set_paused(true);
            }
            std::thread::sleep(std::time::Duration::from_millis(300));
            search.stop();
            wait_until_done(&search);
            assert_work_quiescent(&search);
        }
    }
    #[test]
    fn scan_finishes_and_finds_files_and_directories() {
        let directory = private_temp_dir();
        let root = directory.path();
        fs::create_dir_all(root.join("needle-folder")).unwrap();
        fs::write(root.join("needle-file.txt"), "x").unwrap();
        let names = collect_names(&Search::start(
            "needle".into(),
            vec![root.to_path_buf(), root.join("needle-folder")],
        ));
        assert!(names.contains(&"needle-file.txt".to_string()));
        assert!(names.contains(&"needle-folder".to_string()));
    }

    fn nested_target_tree(root: &Path) -> (PathBuf, PathBuf) {
        let parent = root.join("parent");
        let nested = parent.join("nested");
        fs::create_dir_all(nested.join("deeper")).unwrap();
        for file in [
            "top-target.txt",
            "nested/child-target.txt",
            "nested/deeper/deep-target.txt",
        ] {
            fs::write(parent.join(file), "x").unwrap();
        }
        (parent, nested)
    }

    fn assert_deduped_target_paths(parent: PathBuf, nested_root: PathBuf) {
        let mut expected = [
            parent.join("top-target.txt"),
            nested_root.join("child-target.txt"),
            nested_root.join("deeper/deep-target.txt"),
        ];
        let search = Search::start("target".into(), vec![nested_root, parent]);
        let mut paths: Vec<_> = collect_entries(&search)
            .into_iter()
            .map(|entry| entry.path)
            .collect();
        paths.sort();
        expected.sort();
        assert_eq!(paths, expected);
        assert_eq!(search.pending(), 0);
    }

    #[test]
    fn overlapping_nested_roots_are_scanned_only_once() {
        let directory = private_temp_dir();
        let (parent, nested) = nested_target_tree(directory.path());
        assert_deduped_target_paths(parent, nested);
    }

    #[cfg(unix)]
    #[test]
    fn overlapping_symlink_roots_are_deduplicated_and_keep_the_display_prefix() {
        let directory = private_temp_dir();
        let (parent, nested) = nested_target_tree(directory.path());
        let alias = directory.path().join("alias");
        std::os::unix::fs::symlink(nested, &alias).unwrap();
        assert_deduped_target_paths(parent, alias);
    }

    #[cfg(unix)]
    #[test]
    fn unmatched_directory_timestamps_break_equal_priority_ties() {
        let directory = private_temp_dir();
        let root = directory.path();
        for (name, timestamp) in [("aaa", 1_000), ("zzz", 2_000)] {
            let path = root.join(name);
            fs::create_dir(&path).unwrap();
            fs::write(path.join(format!("needle-{name}")), "x").unwrap();
            fs::File::open(path)
                .unwrap()
                .set_modified(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(timestamp))
                .unwrap();
        }
        let search = start_fixture_search(root, "needle", 1, mount::is_external_mount);
        assert_eq!(collect_names(&search), ["needle-zzz", "needle-aaa"]);
    }

    #[test]
    fn child_is_published_while_parent_is_blocked_sending_a_result() {
        let directory = private_temp_dir();
        let root = directory.path();
        fs::create_dir(root.join("match-child")).unwrap();
        let tier = priority::SubtreeTier::User;
        let parent = QueuedDir::new(
            priority::rank_dir(root.to_path_buf(), tier, 0),
            root.canonicalize().unwrap(),
        );
        let mut work_state = Work::new(BinaryHeap::new(), BinaryHeap::new(), HashSet::new(), 2);
        work_state.outstanding = 1;
        let work = (Mutex::new(work_state), Condvar::new());
        let (tx, receiver) = mpsc::sync_channel(0);
        let paused = AtomicBool::new(false);
        let cancel = AtomicBool::new(false);
        let ctx = ScanContext {
            query: &SearchQuery::parse("match"),
            filter: FileFilter::All,
            #[cfg(target_os = "macos")]
            root_policy: RootPolicy::default(),
            previews: None,
            discovery_sample: None,
            discovery_hints: None,
            #[cfg(any(target_os = "macos", all(test, unix)))]
            folder_hints: None,
            tx: &tx,
            paused: &paused,
            cancel: &cancel,
            work: &work,
            priority_context: &priority::PriorityContext::from_env(),
            is_external_mount: mount::is_external_mount,
        };
        let published = thread::scope(|scope| {
            scope.spawn(|| ctx.scan_directory(parent, false));
            let (lock, cv) = &work;
            let (state, _) = cv
                .wait_timeout_while(
                    lock.lock().unwrap(),
                    std::time::Duration::from_secs(5),
                    |state| state.local_queue.is_empty(),
                )
                .unwrap();
            let published = state.local_queue.len() == 1 && state.outstanding == 2;
            cancel.store(true, Ordering::Relaxed);
            cv.notify_all();
            published
        });
        drop(receiver);
        assert!(published);
    }

    #[test]
    fn pausing_and_resuming_preserves_all_batched_results() {
        let directory = private_temp_dir();
        let root = directory.path();
        for n in 0..600 {
            fs::write(root.join(format!("match-root-{n}")), "x").unwrap();
        }
        for i in 0..64 {
            let path = root.join(format!("sub-{i}"));
            fs::create_dir(&path).unwrap();
            fs::write(path.join("match-child"), "x").unwrap();
        }
        let search = Search::start("match".into(), vec![root.to_path_buf()]);
        let first = search
            .receiver
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
            .1;
        search.set_paused(true);
        assert!(!search.done());
        search.set_paused(false);
        let entries = collect_entries(&search);
        assert_eq!(entries.len() + 1, 664);
        let paths: HashSet<_> = entries
            .into_iter()
            .map(|entry| entry.path)
            .chain([first.path])
            .collect();
        assert_eq!(paths.len(), 664);
        assert_eq!(search.pending(), 0);
        assert_work_quiescent(&search);
    }

    #[test]
    fn expand_root_line_handles_tilde_env_vars_and_literal_percents() {
        let home = Path::new("/home/alice");
        let lookup = |key: &str| -> Option<String> {
            match key {
                "USER" => Some("alice".into()),
                "ORG" => Some("acme".into()),
                "USERPROFILE" => Some(r"C:\Users\alice".into()),
                "EMPTY" => Some(String::new()),
                "RECURSIVE" => Some("%OTHER%".into()),
                "OTHER" => Some("expanded".into()),
                _ => None,
            }
        };

        for (input, expected) in [
            ("~", Some("/home/alice")),
            ("~/Desktop", Some("/home/alice/Desktop")),
            (r"~\Desktop", Some(r"/home/alice\Desktop")),
            ("~bob/Documents", Some("~bob/Documents")),
            ("/run/media/%USER%/*", Some("/run/media/alice/*")),
            (
                "/run/media/%USER%/My Drive",
                Some("/run/media/alice/My Drive"),
            ),
            (r"%USERPROFILE%\Desktop", Some(r"C:\Users\alice\Desktop")),
            (
                r"%USERPROFILE%\Saved Games",
                Some(r"C:\Users\alice\Saved Games"),
            ),
            ("/mnt/%ORG%/%USER%/data", Some("/mnt/acme/alice/data")),
            ("/mnt/%ORG%/%MISSING%/data", None),
            ("/mnt/%MISSING%/%USER%/data", None),
            ("/run/media/%EMPTY%/*", None),
            ("%APPDATA%", None),
            ("~/100%done", Some("/home/alice/100%done")),
            ("~/50%off/100%done", Some("/home/alice/50%off/100%done")),
            ("~/50%off-100%done", Some("/home/alice/50%off-100%done")),
            (
                "~/save%20file%20name",
                Some("/home/alice/save%20file%20name"),
            ),
            ("~/100%-%USER%", Some("/home/alice/100%-alice")),
            ("~/a%50%b", Some("/home/alice/a%50%b")),
            ("~/a%b=c%d", Some("/home/alice/a%b=c%d")),
            ("~/a%%b", Some("/home/alice/a%%b")),
            ("~/a%b%c", None),
            ("/tmp/%RECURSIVE%", Some("/tmp/%OTHER%")),
        ] {
            assert_eq!(
                expand_root_line(input, home, lookup).as_deref(),
                expected,
                "input: {input}"
            );
        }
    }

    #[test]
    fn platform_roots_expand_with_standard_env_vars() {
        let home = Path::new("/home/alice");
        let lookup = |key: &str| -> Option<String> {
            match key {
                "USER" => Some("alice".into()),
                "USERPROFILE" => Some(r"C:\Users\alice".into()),
                "APPDATA" => Some(r"C:\Users\alice\AppData\Roaming".into()),
                "LOCALAPPDATA" => Some(r"C:\Users\alice\AppData\Local".into()),
                _ => None,
            }
        };

        let linux_config = include_str!("../../../src/assets/roots_linux.txt");
        let linux_roots: Vec<&str> = linux_config.lines().map(str::trim).collect();
        for expected in ["/run/media/%USER%/*", "/media/%USER%/*", "/mnt/*"] {
            assert!(
                linux_roots.contains(&expected),
                "roots_linux.txt missing {expected}"
            );
        }

        for (name, config) in [
            ("roots_linux.txt", linux_config),
            (
                "roots_mac.txt",
                include_str!("../../../src/assets/roots_mac.txt"),
            ),
            (
                "roots_windows.txt",
                include_str!("../../../src/assets/roots_windows.txt"),
            ),
        ] {
            for line in config
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty() && !line.starts_with('#'))
            {
                assert!(
                    expand_root_line(line, home, lookup).is_some(),
                    "{name} failed to expand line: {line}"
                );
            }
        }
    }

    #[test]
    fn work_queue_prioritizes_local_dirs_and_caps_external_concurrency() {
        let cv = Condvar::new();
        let mut local_queue = BinaryHeap::new();
        let mut external_queue = BinaryHeap::new();
        let mut visited = HashSet::new();

        for (path, tier) in [
            (
                PathBuf::from("/local/.zzzzqxyz"),
                priority::SubtreeTier::SystemHidden,
            ),
            (PathBuf::from("/local/alpha"), priority::SubtreeTier::User),
        ] {
            visited.insert(path.clone());
            local_queue.push(QueuedDir::new(
                priority::rank_dir(path.clone(), tier, 0),
                path,
            ));
        }
        for (path, tier) in [
            (
                PathBuf::from("/external/music"),
                priority::SubtreeTier::CuratedRoot,
            ),
            (
                PathBuf::from("/external/documents"),
                priority::SubtreeTier::CuratedRoot,
            ),
            (
                PathBuf::from("/external/videos"),
                priority::SubtreeTier::User,
            ),
        ] {
            visited.insert(path.clone());
            external_queue.push(QueuedDir::new(
                priority::rank_dir(path.clone(), tier, 0),
                path,
            ));
        }

        let mut work = Work::new(local_queue, external_queue, visited, 16);
        assert_eq!(work.max_external, 2);
        assert_eq!(work.outstanding, 5);

        // Local directories always pop before external ones regardless of directory priority.
        let mut popped = Vec::new();
        for _ in 0..2 {
            let (dir, is_external) = work.try_pop().unwrap();
            assert!(!is_external);
            popped.push(dir.canonical);
        }
        assert_eq!(
            popped,
            [
                PathBuf::from("/local/alpha"),
                PathBuf::from("/local/.zzzzqxyz")
            ]
        );
        assert_eq!(work.external_active, 0);

        // External directories are capped at max_external (2) active workers.
        let (ext1, is_ext1) = work.try_pop().unwrap();
        let std::cmp::Reverse((tier1, _, _, _, ext1)) = ext1.rank;
        let (ext2, is_ext2) = work.try_pop().unwrap();
        let std::cmp::Reverse((tier2, _, _, _, ext2)) = ext2.rank;
        assert!(is_ext1 && is_ext2);
        assert_eq!(tier1, priority::SubtreeTier::CuratedRoot);
        assert_eq!(tier2, priority::SubtreeTier::CuratedRoot);
        assert_ne!(ext1, ext2);
        assert_eq!(work.external_active, 2);
        assert!(work.try_pop().is_none());

        // Finishing one external directory frees a slot for the third external directory.
        work.finish_dir(true, &cv);
        assert_eq!(work.external_active, 1);
        let (ext3, is_ext3) = work.try_pop().unwrap();
        let std::cmp::Reverse((tier3, _, _, _, ext3)) = ext3.rank;
        assert!(is_ext3);
        assert_eq!(tier3, priority::SubtreeTier::User);
        assert_ne!(ext3, ext1);
        assert_ne!(ext3, ext2);
        assert_eq!(work.external_active, 2);

        // Duplicate canonical paths are ignored; new child dirs respect local/external split.
        work.push_dir(
            QueuedDir::new(
                priority::rank_dir(
                    PathBuf::from("/external/music"),
                    priority::SubtreeTier::CuratedRoot,
                    0,
                ),
                PathBuf::from("/external/music"),
            ),
            true,
            &cv,
        );
        assert_eq!(work.outstanding, 4);
        work.push_dir(
            QueuedDir::new(
                priority::rank_dir(
                    PathBuf::from("/local/new_child"),
                    priority::SubtreeTier::User,
                    0,
                ),
                PathBuf::from("/local/new_child"),
            ),
            false,
            &cv,
        );
        assert_eq!(work.outstanding, 5);
        let (local, is_ext) = work.try_pop().unwrap();
        let std::cmp::Reverse((local_tier, _, _, _, local_child)) = local.rank;
        assert!(!is_ext);
        assert_eq!(local_tier, priority::SubtreeTier::User);
        assert_eq!(local_child, PathBuf::from("/local/new_child"));

        for is_external in [false, false, false, true, true] {
            work.finish_dir(is_external, &cv);
        }
        assert_eq!(work.outstanding, 0);
        assert_eq!(work.external_active, 0);

        // Single- and two-worker searches enforce expected external concurrency caps.
        let single_worker = Work::new(BinaryHeap::new(), BinaryHeap::new(), HashSet::new(), 1);
        assert_eq!(single_worker.max_external, 1);
        let two_workers = Work::new(BinaryHeap::new(), BinaryHeap::new(), HashSet::new(), 2);
        assert_eq!(two_workers.max_external, 2);
    }

    #[test]
    fn external_mount_search_caps_concurrency_delivers_all_results_and_cancels_cleanly() {
        let directory = private_temp_dir();
        let root = directory.path();

        for sub in ["local/a", "local/b"] {
            fs::create_dir_all(root.join(sub)).unwrap();
        }
        fs::write(root.join("local/a/match-local-a.txt"), "x").unwrap();
        fs::write(root.join("local/b/match-local-b.txt"), "x").unwrap();

        let mut expected = vec![
            "match-local-a.txt".to_string(),
            "match-local-b.txt".to_string(),
            "match-ext-nested.txt".to_string(),
        ];
        for i in 0..8 {
            let dir = root.join(format!("external_mount/ext_{i}"));
            fs::create_dir_all(&dir).unwrap();
            let file_name = format!("match-ext-{i}.txt");
            fs::write(dir.join(&file_name), "x").unwrap();
            expected.push(file_name);
        }
        let nested = root.join("external_mount/ext_0/nested");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("match-ext-nested.txt"), "x").unwrap();

        let search = start_test_mount_search(root);
        let received = collect_names(&search);
        wait_until_done(&search);
        assert_eq!(received.len(), expected.len());
        for name in &expected {
            assert!(received.contains(name), "missing result {name}");
        }
        {
            let work = search.work.0.lock().unwrap();
            assert_eq!(work.outstanding, 0);
            assert_eq!(work.external_active, 0);
            assert!((1..=2).contains(&work.peak_external_active));
        }

        // Verify cancellation and receiver disconnection clean up outstanding & external_active.
        for n in 0..600 {
            fs::write(
                root.join(format!("external_mount/ext_0/match-bulk-{n}")),
                "x",
            )
            .unwrap();
        }
        for paused in [false, true] {
            let search = start_test_mount_search(root);
            if paused {
                search.set_paused(true);
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
            search.stop();
            wait_until_done(&search);
            assert_work_quiescent(&search);
        }

        let mut disconnected_search = start_test_mount_search(root);
        let (_dummy_tx, dummy_rx) = mpsc::sync_channel(1);
        drop(std::mem::replace(
            &mut disconnected_search.receiver,
            dummy_rx,
        ));
        wait_until_done(&disconnected_search);
        assert_work_quiescent(&disconnected_search);
    }

    fn collect_sorted_paths(
        query: &str,
        root: &Path,
        filter: FileFilter,
    ) -> Vec<(MatchKind, PathBuf)> {
        let search = Search::start_filtered(
            SearchQuery::parse(query),
            vec![root.to_path_buf()],
            Arc::new(AtomicBool::new(false)),
            filter,
        );
        let mut found = Vec::new();
        loop {
            match search
                .receiver
                .recv_timeout(std::time::Duration::from_secs(5))
            {
                Ok((kind, entry)) => found.push((kind, entry.path)),
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    panic!("{query:?} did not complete within five seconds")
                }
            }
        }
        found.sort_by(|a, b| a.1.cmp(&b.1));
        found
    }

    #[test]
    fn path_aware_globs_match_full_paths_while_filename_globs_match_names() {
        let directory = private_temp_dir();
        let root = directory.path();
        let docs_report = root.join("docs/report.txt");
        let docs_old_report = root.join("docs/old-report.txt");
        let mydocs_report = root.join("mydocs/report.txt");
        let other_report = root.join("other/report.txt");
        let nested_report = root.join("docs/nested/report.txt");
        for path in [
            &docs_report,
            &docs_old_report,
            &mydocs_report,
            &other_report,
            &nested_report,
        ] {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "x").unwrap();
        }
        let paths = |query: &str| -> Vec<PathBuf> {
            collect_sorted_paths(query, root, FileFilter::All)
                .into_iter()
                .map(|(_, path)| path)
                .collect()
        };
        let sorted = |mut items: Vec<PathBuf>| {
            items.sort();
            items
        };

        assert_eq!(paths("glob:**/docs/report.txt"), vec![docs_report.clone()]);
        assert_eq!(paths("glob:docs/report.txt"), vec![docs_report.clone()]);
        assert_eq!(
            paths("docs/*.txt"),
            sorted(vec![docs_report.clone(), docs_old_report.clone()])
        );
        assert_eq!(
            paths("glob:**/docs/**/report.txt"),
            sorted(vec![docs_report.clone(), nested_report.clone()])
        );
        assert_eq!(
            paths("*.txt"),
            sorted(vec![
                docs_report.clone(),
                docs_old_report,
                mydocs_report.clone(),
                other_report.clone(),
                nested_report.clone(),
            ])
        );
        assert_eq!(paths("glob:/**/docs/report.txt"), vec![docs_report.clone()]);
        assert_eq!(
            paths("glob:/**/report.txt"),
            sorted(vec![
                docs_report,
                mydocs_report,
                other_report,
                nested_report,
            ])
        );
    }

    #[test]
    fn rooted_globs_match_under_relative_search_roots() {
        let directory = super::test_directory::private_temp_dir_in(Path::new("."));
        let file = directory.path().join("drill-glob-report.txt");
        fs::write(&file, []).unwrap();
        assert_eq!(
            collect_sorted_paths(
                "glob:/**/drill-glob-report.txt",
                directory.path(),
                FileFilter::All
            ),
            [(MatchKind::Partial, std::path::absolute(file).unwrap())]
        );
    }

    #[test]
    fn app_filters_support_path_aware_globs() {
        let directory = private_temp_dir();
        let root = directory.path();
        let apps_bundle = root.join("apps/Real.APP");
        let other_bundle = root.join("other/Skip.APP");
        for bundle in [&apps_bundle, &other_bundle] {
            fs::create_dir_all(bundle.join("Contents")).unwrap();
        }
        let apps_exe = root.join("apps/Real.EXE");
        let other_exe = root.join("other/Skip.EXE");
        for exe in [&apps_exe, &other_exe] {
            fs::write(exe, []).unwrap();
        }
        assert_eq!(
            collect_sorted_paths("apps/*.app", root, FileFilter::MacBundles),
            vec![(MatchKind::Partial, apps_bundle)]
        );
        assert_eq!(
            collect_sorted_paths("glob:**/apps/*.exe", root, FileFilter::WindowsExecutables),
            vec![(MatchKind::Partial, apps_exe)]
        );
    }
}
