#![forbid(unsafe_code)]
use std::collections::{BinaryHeap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::SystemTime;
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
    queue: BinaryHeap<Priority>,
    outstanding: usize,
    visited: HashSet<PathBuf>,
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
        Self::start_with_context(
            query,
            roots,
            startup_cancel,
            filter,
            previews,
            Arc::new(priority::PriorityContext::from_env()),
            worker_count,
        )
    }

    fn start_with_context(
        query: SearchQuery,
        roots: Vec<PathBuf>,
        startup_cancel: Arc<AtomicBool>,
        filter: FileFilter,
        previews: Option<Arc<Mutex<PreviewPaths>>>,
        priority_context: Arc<priority::PriorityContext>,
        worker_count: usize,
    ) -> Self {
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
        let roots: Vec<PathBuf> = roots
            .into_iter()
            .filter(|p| {
                !startup_cancel.load(Ordering::Relaxed)
                    && fs::canonicalize(p)
                        .ok()
                        .is_some_and(|canonical| visited.insert(canonical))
            })
            .collect();
        let queue: BinaryHeap<Priority> = roots
            .iter()
            .take_while(|_| !startup_cancel.load(Ordering::Relaxed))
            .cloned()
            .map(|path| {
                let (system_attribute, modified) = dir_metadata(&path);
                let tier = priority_context.root_tier(&path, system_attribute);
                priority::rank_dir(path, tier, modified)
            })
            .collect();
        let outstanding = queue.len();
        let work = Arc::new((
            Mutex::new(Work {
                queue,
                outstanding,
                visited,
            }),
            Condvar::new(),
        ));
        let count = worker_count.max(1);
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
                let (parent_tier, dir) = {
                    let (lock, cv) = &*work;
                    let mut state = lock.lock().unwrap();
                    loop {
                        if cancel.load(Ordering::Relaxed) || state.outstanding == 0 {
                            return;
                        }
                        if !paused.load(Ordering::Relaxed) {
                            if let Some(std::cmp::Reverse((tier, _, _, _, dir))) = state.queue.pop()
                            {
                                break (tier, dir);
                            }
                        }
                        state = cv.wait(state).unwrap();
                    }
                };
                if let Ok(entries) = fs::read_dir(dir) {
                    for item in entries.flatten() {
                        wait_while_paused(&paused, &cancel, &work);
                        if cancel.load(Ordering::Relaxed) {
                            break;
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
                            let mut state = lock.lock().unwrap();
                            if state.visited.insert(canonical) {
                                state.queue.push(ranked);
                                state.outstanding += 1;
                                cv.notify_one();
                            }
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
                                    return;
                                }
                                match tx.try_send(hit) {
                                    Ok(()) => break,
                                    Err(mpsc::TrySendError::Full(returned)) => {
                                        hit = returned;
                                        thread::sleep(std::time::Duration::from_millis(5));
                                    }
                                    Err(mpsc::TrySendError::Disconnected(_)) => return,
                                }
                            }
                        }
                    }
                }
                let (lock, cv) = &*work;
                let mut state = lock.lock().unwrap();
                state.outstanding -= 1;
                if state.outstanding == 0 {
                    cv.notify_all();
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

    fn collect_names(search: Search) -> Vec<String> {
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
        let names = collect_names(Search::start_with_context(
            SearchQuery::parse("needle"),
            vec![root.join("Desktop"), root.join("projects")],
            Arc::new(AtomicBool::new(false)),
            FileFilter::All,
            None,
            ctx,
            1,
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
        let names = collect_names(Search::start("needle".into(), vec![root.to_path_buf()]));
        for expected in [
            "needle-git.txt",
            "needle-nm.txt",
            "needle-app.txt",
            "needle-hidden.txt",
        ] {
            assert!(names.contains(&expected.to_string()), "missing {expected}");
        }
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
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !search.done() && std::time::Instant::now() < deadline {
                std::thread::yield_now();
            }
            assert!(
                search.done(),
                "cancelled search did not stop (paused={paused})"
            );
        }
    }
    #[test]
    fn scan_finishes_and_finds_files_and_directories() {
        let directory = private_temp_dir();
        let root = directory.path();
        fs::create_dir_all(root.join("needle-folder")).unwrap();
        fs::write(root.join("needle-file.txt"), "x").unwrap();
        let names = collect_names(Search::start(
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
}
