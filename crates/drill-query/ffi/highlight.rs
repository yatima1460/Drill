//! C bridge compiled into each desktop frontend library. See DrillHighlight.h.
use drill_core::SearchQuery;
use std::ffi::{c_char, c_void, CStr};
use std::path::Path;
use std::ptr;

struct DrillHighlightQuery(SearchQuery);
type Emit = unsafe extern "C" fn(*mut c_void, usize, usize);

#[no_mangle]
unsafe extern "C" fn drill_highlight_prepare(query: *const c_char) -> *mut DrillHighlightQuery {
    if query.is_null() {
        return ptr::null_mut();
    }
    // SAFETY: the caller provided a readable, NUL-terminated string.
    let Ok(query) = unsafe { CStr::from_ptr(query) }.to_str() else {
        return ptr::null_mut();
    };
    Box::into_raw(Box::new(DrillHighlightQuery(SearchQuery::parse(query))))
}

#[no_mangle]
unsafe extern "C" fn drill_highlight_spans(
    query: *const DrillHighlightQuery,
    name: *const c_char,
    context: *mut c_void,
    emit: Option<Emit>,
) {
    // SAFETY: the caller borrows the query and name and supplies the callback context.
    unsafe { emit_spans(query, name, context, emit, false) };
}

#[no_mangle]
unsafe extern "C" fn drill_highlight_app_spans(
    query: *const DrillHighlightQuery,
    name: *const c_char,
    context: *mut c_void,
    emit: Option<Emit>,
) {
    // SAFETY: the caller borrows the query and name and supplies the callback context.
    unsafe { emit_spans(query, name, context, emit, true) };
}

unsafe fn emit_spans(
    query: *const DrillHighlightQuery,
    name: *const c_char,
    context: *mut c_void,
    emit: Option<Emit>,
    app: bool,
) {
    // SAFETY: a non-null query is a live handle returned by drill_highlight_prepare.
    let (Some(query), Some(emit)) = (unsafe { query.as_ref() }, emit) else {
        return;
    };
    if name.is_null() {
        return;
    }
    // SAFETY: the caller provided a readable, NUL-terminated name.
    let Ok(name) = unsafe { CStr::from_ptr(name) }.to_str() else {
        return;
    };
    if app {
        if let Some(stem) = Path::new(name)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|stem| name.starts_with(stem) && query.0.exact_stem(stem))
        {
            // SAFETY: the caller supplied the callback and its context for this call.
            unsafe { emit(context, 0, stem.len()) };
            return;
        }
    }
    for range in query.0.highlight_ranges(name) {
        // SAFETY: the caller supplied the callback and its context for this call.
        unsafe { emit(context, range.start, range.len()) };
    }
}

#[no_mangle]
unsafe extern "C" fn drill_highlight_free(query: *mut DrillHighlightQuery) {
    if !query.is_null() {
        // SAFETY: the owner transfers a live handle back to its original Box.
        drop(unsafe { Box::from_raw(query) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" fn collect(context: *mut c_void, start: usize, length: usize) {
        // SAFETY: the test passes a writable pointer to its result vector.
        unsafe { &mut *context.cast::<Vec<(usize, usize)>>() }.push((start, length));
    }

    #[test]
    fn callback_reports_display_byte_ranges_and_exact_app_stems() {
        let mut spans: Vec<(usize, usize)> = Vec::new();
        let context = ptr::from_mut(&mut spans).cast();
        // SAFETY: all inputs are live, and the callback borrows the local vector synchronously.
        unsafe {
            let query = drill_highlight_prepare(c"jo".as_ptr());
            drill_highlight_spans(query, c"🎵 Jôhanna.txt".as_ptr(), context, Some(collect));
            drill_highlight_free(query);
            assert_eq!(spans, [(5, 3)]);
            spans.clear();

            let query = drill_highlight_prepare(c"fuzzy:jó".as_ptr());
            drill_highlight_spans(query, c"Jô.app".as_ptr(), context, Some(collect));
            assert!(spans.is_empty());
            drill_highlight_app_spans(query, c"Jô.app".as_ptr(), context, Some(collect));
            drill_highlight_free(query);
            assert_eq!(spans, [(0, 3)]);
        }
    }
}
