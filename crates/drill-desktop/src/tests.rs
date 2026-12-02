use super::*;
use std::ffi::CString;
use std::fs;
use std::mem::MaybeUninit;
use std::time::Duration;

fn start(model: &mut Model, query: &str, apps: bool) {
    let query = CString::new(query).unwrap();
    // SAFETY: the query buffer remains valid for this call.
    unsafe { drill_query(model, query.as_ptr(), apps) };
    model.tick(Instant::now() + Duration::from_millis(251));
}

fn settled(model: &mut Model) -> DrillState {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let state = drill_tick(model);
        if !state.can_stop || state.can_continue {
            return state;
        }
        assert!(Instant::now() < deadline, "search did not settle");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn native_row(model: &Model, id: u64) -> DrillRow {
    let mut row = MaybeUninit::uninit();
    // SAFETY: drill_row initializes the entire output on success.
    unsafe {
        assert!(drill_row(model, id, row.as_mut_ptr()));
        row.assume_init()
    }
}

fn name(model: &Model, index: usize) -> String {
    let row = native_row(model, drill_row_id(model, index));
    // SAFETY: the model is still borrowed and no mutation has occurred.
    unsafe { CStr::from_ptr(row.cells[0]) }
        .to_str()
        .unwrap()
        .into()
}

#[test]
fn native_rows_request_photo_thumbnails_through_the_artwork_revision() {
    // A one-pixel PNG with an opaque blue pixel.
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89\
        \0\0\0\rIDATx\x9cc\x90\xaf\xff\xff\x1f\0\x04\xfb\x02\x9d4\xd3a\xe6\0\0\0\0IEND\xaeB\x60\x82";
    let root = test_directory::private_temp_dir();
    fs::write(root.path().join("photo.PNG"), PNG).unwrap();
    fs::write(root.path().join("broken.pNg"), b"broken PNG").unwrap();
    fs::write(root.path().join("photo.png.txt"), PNG).unwrap();
    fs::create_dir(root.path().join("folder.png")).unwrap();
    // The local thumbnail reader verifies every parent without following links.
    let mut model = Model::new(Some(root.path().canonicalize().unwrap()));
    assert_eq!(settled(&mut model).count, 4);
    let id = |filename| {
        let index = (0..model.rows.len())
            .find(|&index| name(&model, index) == filename)
            .unwrap();
        drill_row_id(&model, index)
    };
    let photo = id("photo.PNG");
    let broken = id("broken.pNg");
    let text = id("photo.png.txt");
    let folder = id("folder.png");
    assert!(native_row(&model, photo).image_thumbnail);
    assert!(native_row(&model, broken).image_thumbnail);
    assert!(!native_row(&model, text).image_thumbnail);
    assert!(!native_row(&model, folder).image_thumbnail);

    let mut output = vec![171; drill_icons::THUMBNAIL_BYTES + 2];
    let mut request = |model: &mut Model, id| {
        // SAFETY: the middle of output is a writable thumbnail-sized buffer.
        unsafe { drill_thumbnail(model, id, output.as_mut_ptr().add(1)) }
    };
    let revision = drill_tick(&mut model).icon_revision;
    assert_eq!(request(&mut model, folder), -1);
    assert_eq!(request(&mut model, text), -1);
    // SAFETY: null is supported and the call returns the fallback status.
    let null_status = unsafe { drill_thumbnail(&mut model, photo, std::ptr::null_mut()) };
    assert_eq!(null_status, -1);
    assert_eq!(request(&mut model, photo), 0);
    assert_eq!(request(&mut model, broken), 0);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let state = drill_tick(&mut model);
        let photo_status = request(&mut model, photo);
        let broken_status = request(&mut model, broken);
        assert_ne!(photo_status, -1, "valid thumbnail fell back");
        assert_ne!(broken_status, 1, "corrupt thumbnail decoded");
        if photo_status == 1 && broken_status == -1 {
            assert_ne!(state.icon_revision, revision);
            break;
        }
        assert!(
            Instant::now() < deadline,
            "thumbnail requests did not settle"
        );
        std::thread::sleep(Duration::from_millis(1));
    }

    let pixels = &output[1..=drill_icons::THUMBNAIL_BYTES];
    assert_eq!(pixels.len(), 96 * 96 * 4);
    assert!(pixels.as_chunks::<4>().0.contains(&[31, 127, 255, 255]));
    assert_eq!(output[0], 171);
    assert_eq!(*output.last().unwrap(), 171);
    output.fill(171);
    // SAFETY: output is large enough for a fixed-size thumbnail.
    let broken_status = unsafe { drill_thumbnail(&mut model, broken, output.as_mut_ptr()) };
    assert_eq!(broken_status, -1);
    assert!(output.iter().all(|&byte| byte == 171));

    start(&mut model, "glob:photo.PNG", false);
    assert_eq!(settled(&mut model).count, 1);
    assert_ne!(drill_row_id(&model, 0), photo);
    // SAFETY: output is large enough for a fixed-size thumbnail.
    let stale_status = unsafe { drill_thumbnail(&mut model, photo, output.as_mut_ptr()) };
    assert_eq!(stale_status, -1);
}

#[test]
fn replacing_queries_debounces_and_drops_obsolete_rows_and_selection() {
    let root = test_directory::private_temp_dir();
    fs::write(root.path().join("report"), b"").unwrap();
    fs::write(root.path().join("reporter"), b"").unwrap();
    let mut model = Model::new(Some(root.path().to_owned()));
    let now = Instant::now();
    model.query("report", false, now);
    model.tick(now + Duration::from_millis(249));
    assert_eq!(model.rows.len(), 0);
    assert_eq!(model.status.to_str().unwrap(), "Searching · 0 results");
    model.tick(now + Duration::from_millis(250));
    assert_eq!(settled(&mut model).count, 2);
    assert_eq!(name(&model, 0), "report");
    let old = drill_row_id(&model, 0);
    drill_select(&mut model, old);
    assert_eq!(drill_tick(&mut model).selected_index, 0);
    start(&mut model, "regex:[", false);
    assert_eq!(model.rows.len(), 0);
    assert_eq!(drill_tick(&mut model).selected_index, -1);
    let state = settled(&mut model);
    assert!(!state.can_stop);
    assert!(model.status.to_str().unwrap().starts_with("Invalid regex"));
    assert_eq!(drill_row_id(&model, 0), 0);
    start(&mut model, "report", false);
    settled(&mut model);
    assert_ne!(drill_row_id(&model, 0), old);
    assert!(model.rows.get(old).is_none());
    let now = Instant::now();
    model.query("  ", false, now);
    assert_eq!(model.rows.len(), 0);
    model.tick(now + Duration::from_millis(249));
    assert_eq!(model.rows.len(), 0);
    model.tick(now + Duration::from_millis(250));
    assert_eq!(settled(&mut model).count, 2);

    start(&mut model, "fuzzy:  ", false);
    assert_eq!(settled(&mut model).count, 0);
}

#[test]
fn pagination_uses_one_lookahead_and_continues_the_original_session() {
    let root = test_directory::private_temp_dir();
    for file in ["a.file", "b.file"] {
        fs::write(root.path().join(file), b"").unwrap();
    }
    let mut model = Model::with_limits(Some(root.path().to_owned()), 2, 256);
    assert!(model.can_stop());
    let state = settled(&mut model);
    assert_eq!(state.count, 2);
    assert!(!state.can_continue);
    for file in ["c.file", "d.file", "e.file"] {
        fs::write(root.path().join(file), b"").unwrap();
    }
    start(&mut model, "glob:*.file", false);
    let state = settled(&mut model);
    assert!(state.can_continue && state.can_stop);
    assert_eq!(state.count, 2);
    assert_eq!(
        model.status.to_str().unwrap(),
        "2 results · More results available"
    );
    let selected = drill_row_id(&model, 1);
    drill_select(&mut model, selected);
    drill_sort(&mut model, 0);
    drill_continue(&mut model);
    assert!(settled(&mut model).can_continue);
    assert_eq!(model.rows.len(), 4);
    drill_continue(&mut model);
    assert!(!settled(&mut model).can_stop);
    assert_eq!(drill_row_id(&model, model.rows.selected.unwrap()), selected);
    assert_eq!(
        (0..5).map(|i| name(&model, i)).collect::<Vec<_>>(),
        ["a.file", "b.file", "c.file", "d.file", "e.file"]
    );
    assert_eq!(model.status.to_str().unwrap(), "5 results");

    start(&mut model, "", false);
    assert!(settled(&mut model).can_continue);
    drill_stop(&mut model);
    drill_continue(&mut model);
    assert!(!drill_tick(&mut model).can_continue);
    assert_eq!(model.status.to_str().unwrap(), "Stopped · 2 results");
}

#[test]
fn continue_merges_an_earlier_sibling_into_the_sorted_tree() {
    let root = test_directory::private_temp_dir();
    for file in ["alpha.txt", "zulu.txt"] {
        fs::write(root.path().join(file), []).unwrap();
    }
    let mut model = Model::with_limits(Some(root.path().to_owned()), 1, 1);
    start(&mut model, "glob:*.txt", false);
    assert!(settled(&mut model).can_continue);
    let first = drill_row_id(&model, 0);
    drill_sort(&mut model, 0);
    if name(&model, 0) == "alpha.txt" {
        drill_sort(&mut model, 0);
    }
    drill_select(&mut model, first);

    let actionable = |model: &mut Model| {
        (0..drill_tree_node_count(model))
            .filter_map(|index| {
                let mut node = MaybeUninit::uninit();
                // SAFETY: drill_tree_node initializes the whole output on success.
                let node = unsafe {
                    assert!(drill_tree_node(model, index, node.as_mut_ptr()));
                    node.assume_init()
                };
                (node.row_id != 0).then_some((node.id, node.parent_id, node.row_id, node.row_index))
            })
            .collect::<Vec<_>>()
    };
    let original = actionable(&mut model);
    let order_revision = drill_tree_order_revision(&model);
    drill_continue(&mut model);
    assert_ne!(drill_tree_order_revision(&model), order_revision);
    assert_eq!(settled(&mut model).selected_index, 1);
    assert_eq!(drill_row_id(&model, 1), first);
    let continued = actionable(&mut model);
    assert_eq!(continued.len(), 2);
    assert_eq!(continued[0].1, continued[1].1);
    assert_eq!(continued[0].2, drill_row_id(&model, 0));
    assert_eq!(continued[0].3, 0);
    assert_eq!(continued[1], (original[0].0, original[0].1, first, 1));
}

#[test]
fn page_size_one_distinguishes_an_exact_boundary_from_one_more_hit() {
    let root = test_directory::private_temp_dir();
    fs::write(root.path().join("first.txt"), []).unwrap();
    let mut model = Model::new(Some(root.path().to_owned()));
    drill_model_set_page_size(&mut model, 1);
    start(&mut model, "txt", false);
    let exact = settled(&mut model);
    assert_eq!(exact.count, 1);
    assert!(!exact.can_stop && !exact.can_continue);

    fs::write(root.path().join("second.txt"), []).unwrap();
    start(&mut model, "glob:*.txt", false);
    let extra = settled(&mut model);
    assert_eq!(extra.count, 1);
    assert!(extra.can_continue);
    drill_continue(&mut model);
    let final_page = settled(&mut model);
    assert_eq!(final_page.count, 2);
    assert!(!final_page.can_stop && !final_page.can_continue);
    assert_ne!(name(&model, 0), name(&model, 1));
}

#[test]
fn live_page_changes_keep_the_current_page_start_and_resume_lookahead_once() {
    let root = test_directory::private_temp_dir();
    for index in 0..9 {
        fs::write(root.path().join(format!("{index}.txt")), []).unwrap();
    }
    let mut model = Model::with_limits(Some(root.path().to_owned()), 2, 1);
    start(&mut model, "glob:*.txt", false);
    assert!(settled(&mut model).can_continue);
    assert_eq!(model.rows.len(), 2);
    drill_continue(&mut model);
    assert!(settled(&mut model).can_continue);
    assert_eq!(model.rows.len(), 4);
    let selected_id = drill_row_id(&model, 1);
    drill_select(&mut model, selected_id);

    drill_model_set_page_size(&mut model, 3);
    let expanded = settled(&mut model);
    assert!(expanded.can_continue);
    assert_eq!(expanded.count, 5);
    drill_model_set_page_size(&mut model, 1);
    assert!(model.can_continue());
    assert_eq!(model.rows.len(), 5);
    drill_continue(&mut model);
    assert!(settled(&mut model).can_continue);
    assert_eq!(model.rows.len(), 6);

    drill_model_set_page_size(&mut model, 0);
    assert!(!model.can_continue());
    assert_eq!(model.rows.len(), 7);
    let unlimited = settled(&mut model);
    assert!(!unlimited.can_stop && !unlimited.can_continue);
    assert_eq!(unlimited.count, 9);
    assert_eq!(
        drill_row_id(&model, model.rows.selected.unwrap()),
        selected_id
    );
    drill_sort(&mut model, 0);
    assert_eq!(
        (0..9).map(|i| name(&model, i)).collect::<Vec<_>>(),
        (0..9).map(|i| format!("{i}.txt")).collect::<Vec<_>>()
    );
    drill_model_set_page_size(&mut model, 1);
    assert_eq!(settled(&mut model).count, 9);
    assert!(!model.can_continue());
}

#[test]
fn paging_can_be_enabled_during_bounded_streaming_and_disabled_after_stop() {
    let root = test_directory::private_temp_dir();
    for index in 0..6 {
        fs::write(root.path().join(format!("{index}.txt")), []).unwrap();
    }
    let mut model = Model::with_limits(Some(root.path().to_owned()), 0, 1);
    start(&mut model, "glob:*.txt", false);
    let deadline = Instant::now() + Duration::from_secs(10);
    while model.rows.len() < 3 {
        let before = model.rows.len();
        let state = drill_tick(&mut model);
        assert!(!state.can_continue);
        assert_eq!(state.count - before, usize::from(state.poll_again));
        assert!(Instant::now() < deadline, "search did not stream results");
        std::thread::yield_now();
    }
    drill_model_set_page_size(&mut model, 1);
    let reduced = settled(&mut model);
    assert!(reduced.can_continue);
    assert_eq!(reduced.count, 3);
    drill_stop(&mut model);
    drill_model_set_page_size(&mut model, 0);
    let stopped = settled(&mut model);
    assert!(!stopped.can_stop && !stopped.can_continue);
    assert_eq!(stopped.count, 3);
    start(&mut model, "txt", false);
    let restarted = settled(&mut model);
    assert!(!restarted.can_stop && !restarted.can_continue);
    assert_eq!(restarted.count, 6);
}

#[cfg(unix)]
#[test]
fn lossy_display_names_retain_distinct_original_action_paths() {
    use std::os::unix::ffi::OsStrExt;
    let root = test_directory::private_temp_dir();
    let paths: Vec<_> = [b"doc-\xff" as &[u8], b"doc-\xfe"]
        .iter()
        .map(|b| root.path().join(std::ffi::OsStr::from_bytes(b)))
        .collect();
    let mut model = Model::new(Some(root.path().to_owned()));
    #[cfg(target_os = "linux")]
    {
        for path in &paths {
            fs::write(path, b"").unwrap();
        }
        start(&mut model, "doc-", false);
        assert_eq!(settled(&mut model).count, 2);
    }
    #[cfg(target_os = "macos")]
    {
        // APFS rejects these byte sequences on creation. Exercise the same
        // table boundary with paths supplied by a synthetic Unix mount.
        model.rows.append(
            paths
                .iter()
                .map(|path| {
                    (
                        drill_core::MatchKind::Partial,
                        drill_core::Entry {
                            path: path.clone(),
                            name: path.file_name().unwrap().to_string_lossy().into_owned(),
                            size: Some(0),
                            modified: None,
                            is_dir: false,
                        },
                    )
                        .into()
                })
                .collect(),
        );
    }
    assert_eq!(name(&model, 0), name(&model, 1));
    let actual: std::collections::HashSet<_> = (0..2)
        .map(|i| {
            let item = native_row(&model, drill_row_id(&model, i));
            assert!(!item.registered_app && item.desktop_id.is_null());
            // SAFETY: the borrowed pointer is the model's NUL-terminated Unix path.
            unsafe { CStr::from_ptr(item.path) }.to_bytes().to_vec()
        })
        .collect();
    for path in paths {
        assert!(actual.contains(path.as_os_str().as_bytes()));
    }
}

#[cfg(windows)]
#[test]
fn explicit_windows_apps_root_emits_only_executables() {
    use std::os::windows::ffi::OsStrExt;
    let root = test_directory::private_temp_dir();
    let exe = root.path().join("Tést.ExE");
    fs::write(&exe, b"exe").unwrap();
    fs::write(root.path().join("note.txt"), b"text").unwrap();
    fs::create_dir(root.path().join("folder.exe")).unwrap();
    let mut model = Model::new(Some(root.path().to_owned()));
    start(&mut model, "", true);
    assert_eq!(settled(&mut model).count, 1);
    let row = native_row(&model, drill_row_id(&model, 0));
    assert!(!row.registered_app && !row.directory);
    let expected = exe
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    for (index, unit) in expected.into_iter().enumerate() {
        // SAFETY: the model owns a terminated path. A premature terminator
        // fails this assertion before the next unit can be read.
        let actual = unsafe { *row.path.add(index) };
        assert_eq!(actual, unit);
    }
}

#[test]
fn backlog_requests_one_bounded_turn_and_idle_or_paused_scans_back_off() {
    let root = test_directory::private_temp_dir();
    for name in ["one.txt", "two.txt", "three.txt", "four.txt"] {
        fs::write(root.path().join(name), b"").unwrap();
    }
    let mut model = Model::with_limits(Some(root.path().to_owned()), 3, 1);
    let now = Instant::now();
    model.query("old", false, now);
    assert!(!drill_tick(&mut model).poll_again);
    model.query("txt", false, now - Duration::from_millis(250));
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut full_turns = 0;
    // A one-hit budget makes backlog detection deterministic even on slow disks.
    while !model.can_continue() {
        let previous = model.rows.len();
        let state = drill_tick(&mut model);
        if state.poll_again {
            assert_eq!(model.rows.len(), previous + 1);
            full_turns += 1;
        } else {
            assert_eq!(model.rows.len(), previous);
            std::thread::yield_now();
        }
        assert!(Instant::now() < deadline, "search did not pause");
    }
    assert_eq!(full_turns, 3);
    assert!(!drill_tick(&mut model).poll_again);
    drill_continue(&mut model);
    assert!(!settled(&mut model).poll_again);
    assert_eq!(model.rows.len(), 4);
}
