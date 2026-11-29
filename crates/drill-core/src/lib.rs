#![forbid(unsafe_code)]
use std::collections::{BinaryHeap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::SystemTime;
mod mount;
mod priority;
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

/// Discovers platform roots, checking cancellation between filesystem operations.
pub fn default_roots_with_cancel(cancel: &AtomicBool) -> Vec<PathBuf> {
    let config = if cfg!(target_os = "windows") {
        include_str!("../../../src/assets/roots_windows.txt")
    } else if cfg!(target_os = "macos") {
        include_str!("../../../src/assets/roots_mac.txt")
    } else {
        include_str!("../../../src/assets/roots_linux.txt")
    };
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let mut roots = Vec::new();
    for line in config
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Some(expanded) = expand_root_line(line, &home, |key| std::env::var(key).ok()) else {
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
                if let Ok(entries) = fs::read_dir(parent) {
                    roots.extend(
                        entries
                            .flatten()
                            .take_while(|_| !cancel.load(Ordering::Relaxed))
                            .filter(|e| {
                                e.file_name()
                                    .to_string_lossy()
                                    .starts_with(name_prefix.as_ref())
                                    && e.path().is_dir()
                            })
                            .map(|e| e.path()),
                    );
                }
            } else if path.is_dir() {
                roots.push(path);
            }
        }
    }
    #[cfg(target_os = "linux")]
    if !cancel.load(Ordering::Relaxed) {
        let candidates = desktop_roots(
            &home,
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
        roots.push(home);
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

fn dir_metadata(path: &Path) -> (bool, u64) {
    let metadata = fs::metadata(path).ok();
    #[cfg(windows)]
    let system_attribute = {
        use std::os::windows::fs::MetadataExt;
        metadata
            .as_ref()
            .is_some_and(|m| m.file_attributes() & 0x6 != 0)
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

// Keep only a bounded window of ordinary exact hits while a system lookup is
// outstanding. Once there are already many exact hits, the walk owns all new ones.
#[derive(Default)]
struct PreviewPaths {
    early: HashSet<PathBuf>,
    walked: HashSet<PathBuf>,
    finished: bool,
}
impl PreviewPaths {
    fn admit_walk(shared: &Mutex<Self>, path: &Path) -> bool {
        {
            let state = shared.lock().unwrap();
            if state.finished && state.early.is_empty() {
                return true;
            }
        }
        let Some(key) = entry_key(path) else {
            return true;
        };
        let mut state = shared.lock().unwrap();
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

struct Work {
    local_queue: BinaryHeap<Priority>,
    external_queue: BinaryHeap<Priority>,
    outstanding: usize,
    external_active: usize,
    max_external: usize,
    visited: HashSet<PathBuf>,
    #[cfg(test)]
    peak_external_active: usize,
}

impl Work {
    fn new(
        local_queue: BinaryHeap<Priority>,
        external_queue: BinaryHeap<Priority>,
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

    fn try_pop(&mut self) -> Option<(priority::SubtreeTier, PathBuf, bool)> {
        if let Some(std::cmp::Reverse((tier, _, _, _, dir))) = self.local_queue.pop() {
            return Some((tier, dir, false));
        }
        if self.external_active < self.max_external {
            if let Some(std::cmp::Reverse((tier, _, _, _, dir))) = self.external_queue.pop() {
                self.external_active += 1;
                #[cfg(test)]
                {
                    self.peak_external_active = self.peak_external_active.max(self.external_active);
                }
                return Some((tier, dir, true));
            }
        }
        None
    }

    fn push_dir(&mut self, canonical: PathBuf, ranked: Priority, is_external: bool, cv: &Condvar) {
        if self.visited.insert(canonical) {
            if is_external {
                self.external_queue.push(ranked);
            } else {
                self.local_queue.push(ranked);
            }
            self.outstanding += 1;
            if !is_external || self.external_active < self.max_external {
                cv.notify_one();
            }
        }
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

struct SearchConfig {
    priority_context: Arc<priority::PriorityContext>,
    worker_count: usize,
    is_external_mount: fn(&Path) -> bool,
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
        Self::start_remaining(query, roots, startup_cancel, filter, None)
    }

    fn start_remaining(
        query: SearchQuery,
        roots: Vec<PathBuf>,
        startup_cancel: Arc<AtomicBool>,
        filter: FileFilter,
        previews: Option<Arc<Mutex<PreviewPaths>>>,
    ) -> Self {
        let worker_count = thread::available_parallelism()
            .map_or(4, |v| v.get())
            .clamp(1, 16);
        Self::start_with_config(
            query,
            roots,
            startup_cancel,
            filter,
            previews,
            SearchConfig {
                priority_context: Arc::new(priority::PriorityContext::from_env()),
                worker_count,
                is_external_mount: mount::is_external_mount,
            },
        )
    }

    fn start_with_config(
        query: SearchQuery,
        roots: Vec<PathBuf>,
        startup_cancel: Arc<AtomicBool>,
        filter: FileFilter,
        previews: Option<Arc<Mutex<PreviewPaths>>>,
        config: SearchConfig,
    ) -> Self {
        let SearchConfig {
            priority_context,
            worker_count,
            is_external_mount,
        } = config;
        let roots = if query.error().is_some() {
            Vec::new()
        } else {
            roots
        };
        let query = Arc::new(query);
        let paused = Arc::new(AtomicBool::new(false));
        let (tx, receiver) = mpsc::sync_channel(512);
        let cancel = Arc::new(AtomicBool::new(false));
        let mut visited = HashSet::new();
        let mut local_queue = BinaryHeap::new();
        let mut external_queue = BinaryHeap::new();
        for path in roots {
            if startup_cancel.load(Ordering::Relaxed) {
                break;
            }
            let path = if query.matches_path() && path.is_relative() {
                std::path::absolute(&path).unwrap_or(path)
            } else {
                path
            };
            let Ok(canonical) = fs::canonicalize(&path) else {
                continue;
            };
            if !visited.insert(canonical.clone()) {
                continue;
            }
            let is_external = is_external_mount(&canonical);
            if startup_cancel.load(Ordering::Relaxed) {
                break;
            }
            let (system_attribute, modified) = dir_metadata(&path);
            let tier = priority_context.root_tier(&path, system_attribute);
            let ranked = priority::rank_dir(path, tier, modified);
            if is_external {
                external_queue.push(ranked);
            } else {
                local_queue.push(ranked);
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
            let priority_context = priority_context.clone();
            workers.push(thread::spawn(move || loop {
                let (parent_tier, dir, is_external) = {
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
                let mut stop_worker = false;
                let mut disconnected = false;
                if let Ok(entries) = fs::read_dir(dir) {
                    'entries: for item in entries.flatten() {
                        wait_while_paused(&paused, &cancel, &work);
                        if cancel.load(Ordering::Relaxed) {
                            stop_worker = true;
                            break 'entries;
                        }
                        let path = item.path();
                        let Ok(kind) = item.file_type() else { continue };
                        let accepted = filter.accepts(&path, kind);
                        let mut file_name = None;
                        if kind.is_dir()
                            && !kind.is_symlink()
                            && !(filter == FileFilter::MacBundles && accepted)
                        {
                            let canonical =
                                fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                            let child_external = is_external || is_external_mount(&canonical);
                            let name = item.file_name().to_string_lossy().into_owned();
                            let (system_attribute, modified) = dir_metadata(&path);
                            let tier = priority_context.child_tier(
                                parent_tier,
                                &path,
                                &name,
                                system_attribute,
                            );
                            let ranked = priority::rank_dir(path.clone(), tier, modified);
                            if accepted {
                                file_name = Some(name);
                            }
                            let (lock, cv) = &*work;
                            lock.lock()
                                .unwrap()
                                .push_dir(canonical, ranked, child_external, cv);
                        }
                        if !accepted {
                            continue;
                        }
                        let name = file_name
                            .unwrap_or_else(|| item.file_name().to_string_lossy().into_owned());
                        let rank = if filter != FileFilter::All
                            && path
                                .file_stem()
                                .is_some_and(|stem| query.exact_stem(&stem.to_string_lossy()))
                        {
                            Some(MatchKind::Exact)
                        } else if query.matches_path() {
                            query.classify_path(&path.to_string_lossy())
                        } else {
                            query.classify(&name)
                        };
                        if let Some(rank) = rank {
                            if rank == MatchKind::Exact {
                                if let Some(previews) = &previews {
                                    if !PreviewPaths::admit_walk(previews, &path) {
                                        continue;
                                    }
                                }
                            }
                            let metadata = item.metadata().ok();
                            let entry = Entry {
                                path,
                                name,
                                size: metadata.as_ref().map(|m| m.len()),
                                modified: metadata.and_then(|m| m.modified().ok()),
                                is_dir: kind.is_dir(),
                            };
                            let mut hit = (rank, entry);
                            loop {
                                wait_while_paused(&paused, &cancel, &work);
                                if cancel.load(Ordering::Relaxed) {
                                    stop_worker = true;
                                    break 'entries;
                                }
                                match tx.try_send(hit) {
                                    Ok(()) => break,
                                    Err(mpsc::TrySendError::Full(returned)) => {
                                        hit = returned;
                                        thread::sleep(std::time::Duration::from_millis(5));
                                    }
                                    Err(mpsc::TrySendError::Disconnected(_)) => {
                                        disconnected = true;
                                        stop_worker = true;
                                        break 'entries;
                                    }
                                }
                            }
                        }
                    }
                }
                {
                    let (lock, cv) = &*work;
                    let mut state = lock.lock().unwrap();
                    if disconnected {
                        cancel.store(true, Ordering::Relaxed);
                        cv.notify_all();
                    }
                    state.finish_dir(is_external, cv);
                }
                if stop_worker {
                    return;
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

    fn collect_names(search: &Search) -> Vec<String> {
        let mut names = Vec::new();
        loop {
            match search
                .receiver
                .recv_timeout(std::time::Duration::from_secs(5))
            {
                Ok((_, entry)) => names.push(entry.name),
                Err(mpsc::RecvTimeoutError::Disconnected) => return names,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    panic!("search did not complete within five seconds")
                }
            }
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
        let curated_tier = ctx.root_tier(desktop, false);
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
        let ctx = Arc::new(priority::PriorityContext::with_policy(
            Some(root),
            &[],
            priority::PlatformPolicy::current(),
        ));
        let names = collect_names(&Search::start_with_config(
            SearchQuery::parse("needle"),
            vec![root.join("Desktop"), root.join("projects")],
            Arc::new(AtomicBool::new(false)),
            FileFilter::All,
            None,
            SearchConfig {
                priority_context: ctx,
                worker_count: 1,
                is_external_mount: mount::is_external_mount,
            },
        ));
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
        Search::start_with_config(
            SearchQuery::parse("match"),
            vec![root.to_path_buf()],
            Arc::new(AtomicBool::new(false)),
            FileFilter::All,
            None,
            SearchConfig {
                priority_context: Arc::new(priority::PriorityContext::from_env()),
                worker_count,
                is_external_mount: path_has_external_marker,
            },
        )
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
            local_queue.push(priority::rank_dir(path, tier, 0));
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
            external_queue.push(priority::rank_dir(path, tier, 0));
        }

        let mut work = Work::new(local_queue, external_queue, visited, 16);
        assert_eq!(work.max_external, 2);
        assert_eq!(work.outstanding, 5);

        // Local directories always pop before external ones regardless of directory priority.
        let mut popped = Vec::new();
        for _ in 0..2 {
            let (_tier, dir, is_external) = work.try_pop().unwrap();
            assert!(!is_external);
            popped.push(dir);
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
        let (tier1, ext1, is_ext1) = work.try_pop().unwrap();
        let (tier2, ext2, is_ext2) = work.try_pop().unwrap();
        assert!(is_ext1 && is_ext2);
        assert_eq!(tier1, priority::SubtreeTier::CuratedRoot);
        assert_eq!(tier2, priority::SubtreeTier::CuratedRoot);
        assert_ne!(ext1, ext2);
        assert_eq!(work.external_active, 2);
        assert!(work.try_pop().is_none());

        // Finishing one external directory frees a slot for the third external directory.
        work.finish_dir(true, &cv);
        assert_eq!(work.external_active, 1);
        let (tier3, ext3, is_ext3) = work.try_pop().unwrap();
        assert!(is_ext3);
        assert_eq!(tier3, priority::SubtreeTier::User);
        assert_ne!(ext3, ext1);
        assert_ne!(ext3, ext2);
        assert_eq!(work.external_active, 2);

        // Duplicate canonical paths are ignored; new child dirs respect local/external split.
        work.push_dir(
            PathBuf::from("/external/music"),
            priority::rank_dir(
                PathBuf::from("/external/music"),
                priority::SubtreeTier::CuratedRoot,
                0,
            ),
            true,
            &cv,
        );
        assert_eq!(work.outstanding, 4);
        work.push_dir(
            PathBuf::from("/local/new_child"),
            priority::rank_dir(
                PathBuf::from("/local/new_child"),
                priority::SubtreeTier::User,
                0,
            ),
            false,
            &cv,
        );
        assert_eq!(work.outstanding, 5);
        let (local_tier, local_child, is_ext) = work.try_pop().unwrap();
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
