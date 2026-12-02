//! Shared search and result model for the Win32 and GTK desktop frontends.
#![cfg(any(windows, target_os = "linux", test))]

#[path = "../../drill-query/ffi/highlight.rs"]
mod highlight;
mod icons;
#[cfg(target_os = "linux")]
mod linux_apps;
mod model;
mod result_date;
mod result_order;
mod rows;
mod search;
#[cfg(test)]
#[path = "../../drill-core/src/test_directory.rs"]
mod test_directory;
#[cfg(test)]
mod tests;
mod tree;

use icons::{Artwork, IconResult};
use model::Model;
use rows::Column;
use std::ffi::{c_char, c_int, c_uint, CStr};
use std::time::Instant;
use tree::DrillTreeNode;

#[cfg(windows)]
type DrillPathChar = u16;
#[cfg(unix)]
type DrillPathChar = c_char;

#[cfg(target_os = "linux")]
pub use drill_gtk::mcp_enabled;
#[cfg(windows)]
pub use drill_windows::mcp_enabled;

#[cfg(target_os = "linux")]
pub fn mcp_app_entries(
    query: &drill_core::SearchQuery,
    cancel: &std::sync::atomic::AtomicBool,
) -> Vec<drill_core::Entry> {
    let mut hits = linux_apps::Catalog::load().search(query, cancel);
    hits.sort_by_key(|hit| hit.rank);
    hits.into_iter().map(|hit| hit.entry).collect()
}

#[repr(C)]
struct DrillState {
    revision: u64,
    icon_revision: u64,
    count: usize,
    selected_index: i64,
    status: *const c_char,
    can_stop: bool,
    can_continue: bool,
    poll_again: bool,
}

#[repr(C)]
struct DrillRow {
    cells: [*const c_char; 4],
    path: *const DrillPathChar,
    directory: bool,
    registered_app: bool,
    app_bundle: bool,
    image_thumbnail: bool,
    desktop_id: *const c_char,
}

#[cfg(any(windows, target_os = "linux"))]
pub fn run(root: Option<std::path::PathBuf>) -> i32 {
    #[cfg(windows)]
    drill_icons::prepare_wine_icons();
    // Select the platform crate's native archive even when the only reference
    // to its UI is the C symbol below (not a Rust function or type).
    #[cfg(target_os = "linux")]
    use drill_gtk as _;
    #[cfg(windows)]
    use drill_windows as _;
    unsafe extern "C" {
        fn drill_native_run(model: *mut std::ffi::c_void) -> c_int;
    }
    let mut model = Model::new(root);
    // SAFETY: the UI borrows the model for this synchronous event loop. All its
    // callbacks are serialized on the same thread and finish before returning.
    unsafe { drill_native_run(std::ptr::from_mut(&mut model).cast()) }
}

// The adapters supply the live model borrowed in run(). Every returned string
// is owned by that model; see include/DrillDesktop.h for the borrowing contract.
#[no_mangle]
unsafe extern "C" fn drill_query(model: &mut Model, query: *const c_char, apps: bool) {
    if query.is_null() {
        return;
    }
    // SAFETY: the native search control supplied NUL-terminated UTF-8.
    let query = unsafe { CStr::from_ptr(query) };
    model.query(&query.to_string_lossy(), apps, Instant::now());
}

#[no_mangle]
extern "C" fn drill_tick(model: &mut Model) -> DrillState {
    let poll_again = model.tick(Instant::now());
    DrillState {
        revision: model.revision,
        icon_revision: model.icon_revision,
        count: model.rows.len(),
        selected_index: model.rows.selected.map_or(-1, |index| index as i64),
        status: model.status.as_ptr(),
        can_stop: model.can_stop(),
        can_continue: model.can_continue(),
        poll_again,
    }
}

#[no_mangle]
extern "C" fn drill_stop(model: &mut Model) {
    model.stop();
}

#[no_mangle]
extern "C" fn drill_continue(model: &mut Model) {
    model.resume();
}

#[no_mangle]
extern "C" fn drill_model_set_page_size(model: &mut Model, limit: u32) {
    model.set_page_size(limit as usize);
}

#[no_mangle]
extern "C" fn drill_sort(model: &mut Model, column: c_uint) {
    let column = match column {
        0 => Column::Name,
        1 => Column::Path,
        2 => Column::Size,
        3 => Column::Date,
        _ => return,
    };
    model.rows.sort(column);
    model.revision += 1;
}

#[no_mangle]
extern "C" fn drill_select(model: &mut Model, id: u64) {
    if model.rows.select(id) {
        model.revision += 1;
    }
}

#[no_mangle]
extern "C" fn drill_row_id(model: &Model, index: usize) -> u64 {
    model.rows.id(index).unwrap_or(0)
}

#[no_mangle]
extern "C" fn drill_row_index(model: &Model, id: u64) -> usize {
    model.rows.index_of(id).unwrap_or(usize::MAX)
}

#[no_mangle]
unsafe extern "C" fn drill_row(model: &Model, id: u64, out: *mut DrillRow) -> bool {
    let Some(row) = model.rows.get(id) else {
        return false;
    };
    if out.is_null() {
        return false;
    }
    // SAFETY: out is the caller's writable DrillRow.
    unsafe { out.write(row.native()) };
    true
}

#[no_mangle]
extern "C" fn drill_tree_revision(model: &Model) -> u64 {
    model.rows.revision()
}

#[no_mangle]
extern "C" fn drill_tree_order_revision(model: &Model) -> u64 {
    model.rows.order_revision()
}

#[no_mangle]
extern "C" fn drill_tree_node_count(model: &mut Model) -> usize {
    model.tree.sync(&model.rows)
}

#[no_mangle]
unsafe extern "C" fn drill_tree_node(model: &Model, index: usize, out: *mut DrillTreeNode) -> bool {
    if model.tree.revision() != model.rows.revision() || out.is_null() {
        return false;
    }
    let Some(node) = model.tree.node(&model.rows, index) else {
        return false;
    };
    // SAFETY: out is the caller's writable DrillTreeNode.
    unsafe { out.write(node) };
    true
}

#[no_mangle]
unsafe extern "C" fn drill_tree_row_node(
    model: &Model,
    insertion_index: usize,
    out: *mut DrillTreeNode,
) -> bool {
    if model.tree.revision() != model.rows.revision() || out.is_null() {
        return false;
    }
    let Some(node) = model.tree.row_node(&model.rows, insertion_index) else {
        return false;
    };
    // SAFETY: out is the caller's writable DrillTreeNode.
    unsafe { out.write(node) };
    true
}

#[no_mangle]
unsafe extern "C" fn drill_embedded_icon(
    model: &mut Model,
    id: u64,
    exe: bool,
    appimage: bool,
    rgba: *mut u8,
) -> c_int {
    // SAFETY: the C caller supplies this fixed-size writable buffer or null.
    unsafe {
        request_artwork(
            model,
            id,
            rgba,
            drill_icons::RGBA_BYTES,
            |artwork, entry| artwork.embedded_icon(&entry.path, entry.is_dir, exe, appimage),
        )
    }
}

#[no_mangle]
unsafe extern "C" fn drill_thumbnail(model: &mut Model, id: u64, rgba: *mut u8) -> c_int {
    // SAFETY: the C caller supplies this fixed-size writable buffer or null.
    unsafe {
        request_artwork(
            model,
            id,
            rgba,
            drill_icons::THUMBNAIL_BYTES,
            |artwork, entry| artwork.thumbnail(&entry.path, entry.is_dir),
        )
    }
}

unsafe fn request_artwork(
    model: &mut Model,
    id: u64,
    rgba: *mut u8,
    size: usize,
    request: impl for<'a> FnOnce(&'a mut Artwork, &drill_core::Entry) -> IconResult<'a>,
) -> c_int {
    let Some(row) = model.rows.get(id) else {
        return -1;
    };
    if rgba.is_null() {
        return -1;
    }
    match request(&mut model.artwork, &row.hit.entry) {
        IconResult::Ready(bytes) if bytes.len() == size => {
            // SAFETY: the caller provides the fixed-size output buffer defined
            // by the header; the source is a disjoint, verified RGBA image.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), rgba, size) };
            1
        }
        IconResult::Pending => 0,
        _ => -1,
    }
}
