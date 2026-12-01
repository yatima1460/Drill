use crate::{MatchKind, SearchQuery};
use std::cmp::Reverse;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const MAX_PATHS: usize = 4096;
const MAX_PATH_BYTES: usize = 512 * 1024;

/// An in-memory sample from blank file searches, shared by searches in one session.
/// Matching the sample can change traversal order. Results always come from the live scan.
#[derive(Clone, Default)]
pub struct DiscoveryCache(Arc<SharedSample>);

#[derive(Default)]
struct SharedSample {
    full: AtomicBool,
    sample: Mutex<Sample>,
}

#[derive(Default)]
struct Sample {
    paths: HashSet<Arc<Path>>,
    path_bytes: usize,
}

impl DiscoveryCache {
    pub(crate) fn record(&self, path: &Path) {
        if self.0.full.load(Ordering::Relaxed) {
            return;
        }
        let mut sample = self.0.sample.lock().unwrap();
        if self.0.full.load(Ordering::Relaxed) || sample.paths.contains(path) {
            return;
        }
        let bytes = path.as_os_str().len();
        if bytes <= MAX_PATH_BYTES - sample.path_bytes {
            sample.paths.insert(Arc::from(path));
            sample.path_bytes += bytes;
        } else {
            self.0.full.store(true, Ordering::Relaxed);
            return;
        }
        if sample.paths.len() == MAX_PATHS || sample.path_bytes == MAX_PATH_BYTES {
            self.0.full.store(true, Ordering::Relaxed);
        }
    }

    pub(crate) fn hints(&self, query: &SearchQuery, cancel: &AtomicBool) -> DiscoveryHints {
        let paths: Vec<_> = self
            .0
            .sample
            .lock()
            .unwrap()
            .paths
            .iter()
            .cloned()
            .collect();
        let mut hints = DiscoveryHints::default();
        let matches_path = query.matches_path();
        for path in paths {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let absolute;
            let display_path: &Path = if matches_path && path.is_relative() {
                absolute = match std::path::absolute(&path) {
                    Ok(path) => path,
                    Err(_) => continue,
                };
                &absolute
            } else {
                &path
            };
            let kind = if matches_path {
                query.classify_path(&display_path.to_string_lossy())
            } else {
                display_path
                    .file_name()
                    .and_then(|name| query.classify(&name.to_string_lossy()))
            };
            if let Some((kind, parent)) = kind.zip(display_path.parent()) {
                hints.parents[kind as usize].push(parent.to_path_buf());
            }
        }
        for parents in &mut hints.parents {
            parents.sort_unstable();
            parents.dedup();
        }
        hints
    }
}

// Sorted paths allow testing for a matching descendant without storing or walking
// every ancestor of every sampled file. Path comparisons are component-wise.
#[derive(Default)]
pub(crate) struct DiscoveryHints {
    parents: [Vec<PathBuf>; 3],
}

impl DiscoveryHints {
    pub(crate) fn rank(&self, dir: &Path) -> Option<Reverse<MatchKind>> {
        [MatchKind::Exact, MatchKind::Prefix, MatchKind::Partial]
            .into_iter()
            .find(|&kind| {
                let parents = &self.parents[kind as usize];
                let first = parents.partition_point(|p| p.as_path() < dir);
                parents.get(first).is_some_and(|p| p.starts_with(dir))
            })
            .map(Reverse)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.parents.iter().all(Vec::is_empty)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_stops_at_the_count_limit_across_clones() {
        let cache = DiscoveryCache::default();
        let clone = cache.clone();
        for index in 0..MAX_PATHS {
            let path = format!("path-{index}");
            cache.record(Path::new(&path));
            clone.record(Path::new(&path));
        }
        clone.record(Path::new("one-more"));
        let sample = clone.0.sample.lock().unwrap();
        assert_eq!(sample.paths.len(), MAX_PATHS);
        assert!(cache.0.full.load(Ordering::Relaxed));
    }

    #[test]
    fn sample_stops_at_the_byte_limit_without_retaining_oversized_paths() {
        let cache = DiscoveryCache::default();
        let path = "x".repeat(MAX_PATH_BYTES / 2);
        cache.record(Path::new(&path));
        cache.record(Path::new(&format!("{path}x")));
        cache.record(Path::new("one-more"));
        let sample = cache.0.sample.lock().unwrap();
        assert_eq!(sample.paths.len(), 1);
        assert_eq!(sample.path_bytes, path.len());
        assert!(cache.0.full.load(Ordering::Relaxed));
    }

    #[test]
    fn hints_match_paths_at_component_boundaries_and_choose_the_strongest_match() {
        let cache = DiscoveryCache::default();
        for path in [
            "root/reports-old/exact",
            "root/reports/new/exact",
            "root/reports/other/not-exact",
            "root/issues/unrelated",
        ] {
            cache.record(Path::new(path));
        }
        let cancel = AtomicBool::new(false);
        let hints = cache.hints(&SearchQuery::parse("exact"), &cancel);
        assert_eq!(
            hints.rank(Path::new("root/reports")),
            Some(Reverse(MatchKind::Exact))
        );
        assert_eq!(
            hints.rank(Path::new("root/reports/other")),
            Some(Reverse(MatchKind::Partial))
        );
        assert_eq!(hints.rank(Path::new("root/report")), None);
        assert_eq!(hints.rank(Path::new("root/issues")), None);
        assert!(cache
            .hints(&SearchQuery::parse("absent"), &cancel)
            .is_empty());
        cancel.store(true, Ordering::Relaxed);
        assert!(cache
            .hints(&SearchQuery::parse("exact"), &cancel)
            .is_empty());
    }
}
