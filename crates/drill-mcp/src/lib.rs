//! The opt-in local MCP server. Platform entry points provide persisted consent and, where
//! available, a native application catalog.

mod protocol;
mod search;
mod stdio;

use std::sync::atomic::AtomicBool;

pub type CatalogSearch = fn(&drill_core::SearchQuery, &AtomicBool) -> Vec<drill_core::Entry>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SearchMode {
    Files,
    Apps,
}

#[derive(Debug)]
struct SearchRequest {
    query: String,
    mode: SearchMode,
    limit: usize,
}

struct SearchHit {
    name: String,
    path: String,
    is_dir: bool,
}

struct SearchResult {
    hits: Vec<SearchHit>,
    stop: SearchStop,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SearchStop {
    Complete,
    Limit,
    Timeout,
}

/// Serve MCP on stdin/stdout until the client disconnects or local consent is revoked.
pub fn run_stdio(is_enabled: impl Fn() -> bool, catalog: Option<CatalogSearch>) -> i32 {
    stdio::run(is_enabled, catalog)
}
