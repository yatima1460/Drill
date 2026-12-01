use super::*;
use crate::rows::Column;
use crate::search::Hit;
use drill_core::{Entry, MatchKind};
use std::ffi::CStr;

fn hit(rank: MatchKind, path: impl Into<PathBuf>, directory: bool) -> Hit {
    let path = path.into();
    let name = path
        .file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned();
    (
        rank,
        Entry {
            path,
            name,
            size: None,
            modified: None,
            is_dir: directory,
        },
    )
        .into()
}

fn snapshot(tree: &mut Tree, rows: &Rows) -> Vec<(String, DrillTreeNode)> {
    (0..tree.sync(rows))
        .map(|index| {
            let node = tree.node(index).unwrap();
            // SAFETY: the snapshot owns this string while copying it.
            let name = unsafe { CStr::from_ptr(node.name) };
            (name.to_str().unwrap().to_owned(), node)
        })
        .collect()
}

#[test]
fn streaming_and_sort_change_sibling_order_while_preserving_node_and_row_identity() {
    use MatchKind::{Exact, Partial};

    let mut rows = Rows::new();
    let mut tree = Tree::default();
    rows.append(vec![
        hit(Partial, "beta/same.txt", false),
        hit(Partial, "alpha/same.txt", false),
    ]);
    let initial = snapshot(&mut tree, &rows);
    let beta = &initial[0].1;
    let beta_file = &initial[1].1;
    let alpha = &initial[2].1;
    let alpha_file = &initial[3].1;
    assert_eq!(initial[0].0, "beta");
    assert_eq!(beta.parent_id, 0);
    assert_eq!((beta.row_id, beta.row_index), (0, usize::MAX));
    assert_eq!(beta_file.parent_id, beta.id);
    assert_eq!(initial[2].0, "alpha");
    assert_eq!(alpha_file.parent_id, alpha.id);
    assert_eq!(initial[1].0, initial[3].0);
    assert_ne!(beta_file.id, alpha_file.id);
    assert!(rows.select(beta_file.row_id));

    rows.append(vec![
        hit(Exact, "alpha/new.txt", false),
        hit(Partial, "beta", true),
    ]);
    let streamed = snapshot(&mut tree, &rows);
    assert_eq!(
        streamed
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>(),
        ["alpha", "new.txt", "same.txt", "beta", "same.txt"]
    );
    assert_eq!(streamed[0].1.id, alpha.id);
    assert_eq!(streamed[2].1.id, alpha_file.id);
    let promoted = &streamed[3].1;
    assert_eq!(promoted.id, beta.id);
    assert_eq!(Some(promoted.row_id), rows.id(promoted.row_index));
    assert!(rows.get(promoted.row_id).unwrap().hit.entry.is_dir);
    assert_eq!(streamed[4].1.id, beta_file.id);

    rows.sort(Column::Name);
    rows.sort(Column::Name);
    let sorted = snapshot(&mut tree, &rows);
    assert_eq!(sorted[0].1.id, beta.id);
    assert_eq!(sorted[1].1.id, beta_file.id);
    assert_eq!(sorted[2].1.id, alpha.id);
    assert_eq!(sorted[3].1.id, alpha_file.id);
    for (_, node) in sorted.iter().filter(|(_, node)| node.row_id != 0) {
        assert_eq!(rows.id(node.row_index), Some(node.row_id));
    }
    assert_eq!(
        rows.selected.and_then(|index| rows.id(index)),
        Some(beta_file.row_id)
    );
}

#[test]
fn duplicate_paths_remain_actionable_and_clear_invalidates_all_node_ids() {
    use MatchKind::Partial;

    let mut rows = Rows::new();
    let mut tree = Tree::default();
    let mut duplicate = hit(Partial, "folder/match", false);
    duplicate.entry.name = "Registered name".into();
    rows.append(vec![hit(Partial, "folder/match", false), duplicate]);
    let first = snapshot(&mut tree, &rows);
    assert_eq!(first.len(), 3);
    assert_ne!(first[1].1.row_id, first[2].1.row_id);
    assert_eq!(first[1].1.parent_id, first[2].1.parent_id);
    assert_eq!(first[2].0, "Registered name");

    // The adapter can skip the empty snapshot between two searches.
    rows.clear();
    rows.append(vec![hit(Partial, "folder/match", false)]);
    let next = snapshot(&mut tree, &rows);
    assert_eq!(next.len(), 2);
    for (_, node) in next {
        assert!(first.iter().all(|(_, old)| old.id != node.id));
    }
}

#[cfg(unix)]
#[test]
fn rooted_paths_keep_raw_names_and_distinct_aliases() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use MatchKind::Partial;

    let mut rows = Rows::new();
    let mut tree = Tree::default();
    let first = PathBuf::from(OsStr::from_bytes(b"/r/alias\xff/same"));
    let second = PathBuf::from(OsStr::from_bytes(b"/r/alias\xfe/same"));
    rows.append(vec![
        hit(Partial, first.clone(), false),
        hit(Partial, second.clone(), false),
    ]);
    let nodes = snapshot(&mut tree, &rows);
    assert_eq!(nodes[0].0, "/");
    assert_eq!(nodes[2].0, nodes[4].0);
    assert_ne!(nodes[2].1.id, nodes[4].1.id);
    assert_eq!(rows.get(nodes[3].1.row_id).unwrap().hit.entry.path, first);
    assert_eq!(rows.get(nodes[5].1.row_id).unwrap().hit.entry.path, second);
}

#[cfg(windows)]
#[test]
fn windows_volume_and_unc_share_are_distinct_forest_roots() {
    use MatchKind::Partial;

    let mut rows = Rows::new();
    let mut tree = Tree::default();
    rows.append(vec![
        hit(Partial, r"C:\folder\same", false),
        hit(Partial, r"D:\folder\same", false),
        hit(Partial, r"\\server\share\folder\same", false),
        hit(Partial, r"C:folder\same", false),
    ]);
    let nodes = snapshot(&mut tree, &rows);
    let roots = nodes
        .iter()
        .filter(|(_, node)| node.parent_id == 0)
        .map(|(name, _)| name.trim_end_matches('\\'))
        .collect::<Vec<_>>();
    assert_eq!(roots, ["C:", "D:", r"\\server\share", "C:"]);
    assert_eq!(nodes.iter().filter(|(_, node)| node.row_id != 0).count(), 4);
    assert_ne!(nodes[0].1.id, nodes[9].1.id);
}
