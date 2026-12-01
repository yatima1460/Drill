use crate::{CatalogSearch, SearchHit, SearchMode, SearchRequest, SearchResult, SearchStop};
#[cfg(any(not(windows), test))]
use drill_core::Search;
#[cfg(windows)]
use drill_core::WindowsSearch;
use drill_core::{Entry, FileFilter, SearchQuery};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, TryRecvError},
    Arc, Mutex, Weak,
};
use std::time::{Duration, Instant};

const POLL_INTERVAL: Duration = Duration::from_millis(5);
const MAX_HITS_BYTES: usize = 64 * 1024;
static ACTIVE_SEARCH: Mutex<Weak<AtomicBool>> = Mutex::new(Weak::new());

enum Results {
    #[cfg(any(not(windows), test))]
    Walk(Search),
    #[cfg(windows)]
    Windows(WindowsSearch),
    Catalog(std::vec::IntoIter<Entry>),
    #[cfg(test)]
    Pending,
}

impl Results {
    fn start(
        query: SearchQuery,
        mode: SearchMode,
        catalog: Option<CatalogSearch>,
        cancel: Arc<AtomicBool>,
    ) -> Result<Self, String> {
        if let SearchMode::Apps = mode {
            if let Some(catalog) = catalog {
                return Ok(Self::Catalog(catalog(&query, &cancel).into_iter()));
            }
            if cfg!(target_os = "linux") {
                return Err("The application catalog is unavailable.".into());
            }
        }
        let filter = match mode {
            SearchMode::Files => FileFilter::All,
            SearchMode::Apps if cfg!(windows) => FileFilter::WindowsExecutables,
            SearchMode::Apps => FileFilter::MacBundles,
        };

        #[cfg(windows)]
        return Ok(Self::Windows(WindowsSearch::start(query, cancel, filter)));
        #[cfg(not(windows))]
        Ok(Self::Walk(Search::start_default_filtered(
            query,
            Vec::new(),
            cancel,
            filter,
        )))
    }

    fn next(&mut self) -> Result<Entry, TryRecvError> {
        match self {
            #[cfg(any(not(windows), test))]
            Self::Walk(search) => search.try_recv(),
            #[cfg(windows)]
            Self::Windows(search) => search.try_recv_hit().map(|(_, entry)| entry),
            Self::Catalog(entries) => entries.next().ok_or(TryRecvError::Disconnected),
            #[cfg(test)]
            Self::Pending => Err(TryRecvError::Empty),
        }
    }
}

struct StartupCancellation(Arc<AtomicBool>);

impl StartupCancellation {
    fn reserve(active: &Mutex<Weak<AtomicBool>>) -> Result<Self, String> {
        // The startup and traversal workers hold this token while they can
        // still be blocked in filesystem or catalog calls.
        let mut active = active.lock().unwrap();
        if active.upgrade().is_some() {
            return Err("The previous search is still finishing.".into());
        }
        let cancel = Arc::new(AtomicBool::new(false));
        *active = Arc::downgrade(&cancel);
        Ok(Self(cancel))
    }
}

impl Drop for StartupCancellation {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

pub(super) fn run(
    request: SearchRequest,
    catalog: Option<CatalogSearch>,
    cancel: Arc<AtomicBool>,
    deadline: Instant,
) -> Result<SearchResult, String> {
    let mode = request.mode;
    run_with(
        request,
        &cancel,
        deadline,
        &ACTIVE_SEARCH,
        move |query, cancel| Results::start(query, mode, catalog, cancel),
    )
}

fn run_with(
    request: SearchRequest,
    cancel: &AtomicBool,
    deadline: Instant,
    active: &Mutex<Weak<AtomicBool>>,
    start: impl FnOnce(SearchQuery, Arc<AtomicBool>) -> Result<Results, String> + Send + 'static,
) -> Result<SearchResult, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Search cancelled.".into());
    }
    if request.limit == 0 {
        return Err("The search limit must be positive.".into());
    }
    if request.query.trim().is_empty() {
        return Err("A nonblank search query is required.".into());
    }
    let query = SearchQuery::parse(&request.query);
    if let Some(error) = query.error() {
        return Err(error.into());
    }
    if query.is_empty() {
        return Ok(SearchResult {
            hits: Vec::new(),
            stop: SearchStop::Complete,
        });
    }

    if Instant::now() >= deadline {
        return Ok(SearchResult {
            hits: Vec::new(),
            stop: SearchStop::Timeout,
        });
    }

    let startup_cancel = StartupCancellation::reserve(active)?;
    let worker_cancel = startup_cancel.0.clone();
    let (send, receive) = mpsc::channel();
    std::thread::Builder::new()
        .name("drill-mcp-search-start".into())
        .spawn(move || {
            if !worker_cancel.load(Ordering::Relaxed) {
                let _ = send.send(start(query, worker_cancel));
            }
        })
        .map_err(|_| "Could not start the search.".to_owned())?;

    let mut hits = Vec::new();
    let mut results = None;
    let mut bytes_remaining = MAX_HITS_BYTES;
    let stop = loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("Search cancelled.".into());
        }
        let wait = deadline.saturating_duration_since(Instant::now());
        if wait.is_zero() {
            break SearchStop::Timeout;
        }
        let Some(results) = &mut results else {
            match receive.recv_timeout(wait.min(POLL_INTERVAL)) {
                Ok(started) => results = Some(started?),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("Search startup stopped unexpectedly.".into());
                }
            }
            continue;
        };
        match results.next() {
            Ok(entry) => {
                let Some((hit, bytes)) = public_hit(entry) else {
                    continue;
                };
                if bytes > bytes_remaining {
                    break SearchStop::Limit;
                }
                bytes_remaining -= bytes;
                hits.push(hit);
                if hits.len() == request.limit {
                    break SearchStop::Limit;
                }
            }
            Err(TryRecvError::Empty) => std::thread::sleep(wait.min(POLL_INTERVAL)),
            Err(TryRecvError::Disconnected) => break SearchStop::Complete,
        }
    };
    Ok(SearchResult { hits, stop })
}

fn public_hit(entry: Entry) -> Option<(SearchHit, usize)> {
    let path = if entry.path.is_absolute() {
        entry.path
    } else {
        std::path::absolute(entry.path).ok()?
    };
    let path = path.into_os_string().into_string().ok()?;
    // Allow room for the JSON keys and up to six bytes per byte of string
    // input, so control characters cannot expand the result past the budget.
    let bytes = 64 + 6 * (entry.name.len() + path.len());
    (bytes <= MAX_HITS_BYTES).then_some((
        SearchHit {
            name: entry.name,
            path,
            is_dir: entry.is_dir,
        },
        bytes,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf, time::SystemTime};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let time = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let root =
                std::env::temp_dir().join(format!("drill-mcp-{}-{time}", std::process::id()));
            fs::create_dir(&root).unwrap();
            Self(root)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn request(query: &str, mode: SearchMode, limit: usize) -> SearchRequest {
        SearchRequest {
            query: query.into(),
            mode,
            limit,
        }
    }

    fn fixture_search(
        root: &Fixture,
        query: &str,
        limit: usize,
        filter: FileFilter,
    ) -> SearchResult {
        let path = root.0.clone();
        let mode = match filter {
            FileFilter::All => SearchMode::Files,
            _ => SearchMode::Apps,
        };
        run_with(
            request(query, mode, limit),
            &AtomicBool::new(false),
            Instant::now() + Duration::from_secs(5),
            &Mutex::default(),
            move |query, cancel| {
                Ok(Results::Walk(Search::start_filtered(
                    query,
                    vec![path],
                    cancel,
                    filter,
                )))
            },
        )
        .unwrap()
    }

    #[test]
    fn search_walk_uses_drill_matching_and_full_paths() {
        let root = Fixture::new();
        let path = root.0.join("notes.txt");
        fs::write(&path, "private file contents").unwrap();
        fs::write(root.0.join("notes.csv"), []).unwrap();

        let result = fixture_search(&root, "*.txt", 20, FileFilter::All);
        assert!(matches!(result.stop, SearchStop::Complete));
        assert_eq!(result.hits.len(), 1);
        assert_eq!(result.hits[0].name, "notes.txt");
        assert_eq!(result.hits[0].path, path.to_str().unwrap());
        assert!(!result.hits[0].is_dir);

        let limited = fixture_search(&root, "notes", 1, FileFilter::All);
        assert!(matches!(limited.stop, SearchStop::Limit));
        assert_eq!(limited.hits.len(), 1);
    }

    #[test]
    fn application_filter_returns_bundles() {
        let root = Fixture::new();
        let bundle = root.0.join("Example.app");
        fs::create_dir(&bundle).unwrap();
        fs::write(root.0.join("Example.txt"), []).unwrap();
        let result = fixture_search(&root, "Example", 20, FileFilter::MacBundles);
        assert!(matches!(result.stop, SearchStop::Complete));
        assert_eq!(result.hits.len(), 1);
        assert_eq!(result.hits[0].path, bundle.to_str().unwrap());
        assert!(result.hits[0].is_dir);
    }

    #[test]
    fn byte_limit_keeps_whole_hits() {
        let path = std::env::temp_dir().join("catalog.desktop");
        let name = "\u{001f}".repeat(8 * 1024);
        let hit = Entry {
            name: name.clone(),
            path: path.clone(),
            size: None,
            modified: None,
            is_dir: false,
        };
        let result = run_with(
            request("editor", SearchMode::Apps, 20),
            &AtomicBool::new(false),
            Instant::now() + Duration::from_secs(5),
            &Mutex::default(),
            move |_, _| Ok(Results::Catalog(vec![hit.clone(), hit].into_iter())),
        )
        .unwrap();

        assert!(matches!(result.stop, SearchStop::Limit));
        assert_eq!(result.hits.len(), 1);
        assert_eq!(result.hits[0].name, name);
        assert_eq!(result.hits[0].path, path.to_str().unwrap());
    }

    fn blocked_startup(
        cancel: &AtomicBool,
        blocked: mpsc::Receiver<()>,
        done: mpsc::Sender<bool>,
    ) -> Results {
        let _ = blocked.recv_timeout(Duration::from_secs(5));
        done.send(cancel.load(Ordering::Relaxed)).unwrap();
        Results::Catalog(Vec::new().into_iter())
    }

    #[test]
    fn timeout_interrupts_waiting_for_startup() {
        let (release, blocked) = mpsc::channel::<()>();
        let (done, finished) = mpsc::channel();
        let result = run_with(
            request("notes", SearchMode::Files, 20),
            &AtomicBool::new(false),
            Instant::now() + Duration::from_millis(500),
            &Mutex::default(),
            move |_, cancel| Ok(blocked_startup(&cancel, blocked, done)),
        )
        .unwrap();

        assert!(matches!(result.stop, SearchStop::Timeout));
        assert!(result.hits.is_empty());
        drop(release);
        assert!(finished.recv_timeout(Duration::from_secs(1)).unwrap());
    }

    #[test]
    fn timed_out_traversal_blocks_new_searches_until_its_worker_exits() {
        let active = Mutex::default();
        let cancel = AtomicBool::new(false);
        let (release, blocked) = mpsc::channel::<()>();
        let (done, finished) = mpsc::channel();
        let result = run_with(
            request("notes", SearchMode::Files, 20),
            &cancel,
            Instant::now() + Duration::from_millis(500),
            &active,
            move |_, token| {
                std::thread::spawn(move || {
                    let _ = blocked.recv();
                    let cancelled = token.load(Ordering::Relaxed);
                    drop(token);
                    done.send(cancelled).unwrap();
                });
                Ok(Results::Pending)
            },
        )
        .unwrap();
        assert_eq!(result.stop, SearchStop::Timeout);

        let retry = || {
            run_with(
                request("notes", SearchMode::Files, 20),
                &cancel,
                Instant::now() + Duration::from_secs(5),
                &active,
                |_, _| Ok(Results::Catalog(Vec::new().into_iter())),
            )
        };
        assert!(
            matches!(retry(), Err(message) if message == "The previous search is still finishing.")
        );
        drop(release);
        assert!(finished.recv_timeout(Duration::from_secs(1)).unwrap());
        assert_eq!(retry().unwrap().stop, SearchStop::Complete);
    }

    #[test]
    fn cancellation_interrupts_waiting_for_startup() {
        let criteria = request("notes", SearchMode::Files, 20);
        let deadline = Instant::now() + Duration::from_secs(5);
        let external_cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = external_cancel.clone();
        let (release, blocked) = mpsc::channel::<()>();
        let (done, finished) = mpsc::channel();
        let result = run_with(
            criteria,
            &external_cancel,
            deadline,
            &Mutex::default(),
            move |_, cancel| {
                worker_cancel.store(true, Ordering::Relaxed);
                Ok(blocked_startup(&cancel, blocked, done))
            },
        );

        match result {
            Err(message) => assert_eq!(message, "Search cancelled."),
            Ok(_) => panic!("search unexpectedly succeeded"),
        }
        drop(release);
        assert!(finished.recv_timeout(Duration::from_secs(1)).unwrap());
    }
}
