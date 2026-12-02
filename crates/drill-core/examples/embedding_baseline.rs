//! Stream the Drill search baseline for a synthetic filename corpus.
//!
//! Usage: embedding_baseline ROOT QUERIES [HINTS]
//! QUERIES contains one UTF-8 search query per line. On macOS, HINTS can
//! supply one UTF-8 line per query with tab-separated relative folder paths
//! in priority order. An empty line disables hints for that query.
//! Output is TSV with a zero-based query index, elapsed nanoseconds, match
//! tier and relative path.
//! Each query ends with a three-column row whose tier field is "done".

#![forbid(unsafe_code)]

#[cfg(target_os = "macos")]
use drill_core::{FileFilter, FolderHints, SearchQuery};
use drill_core::{MatchKind, Search};
use std::env;
use std::fs;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::TryRecvError;
#[cfg(target_os = "macos")]
use std::sync::{atomic::AtomicBool, Arc};
use std::thread;
use std::time::Instant;

struct Hit {
    elapsed_ns: u128,
    kind: MatchKind,
    path: PathBuf,
}

fn main() -> io::Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let (root, queries, hints) = match args.as_slice() {
        [root, queries] => (root, queries, None),
        [root, queries, hints] => (root, queries, Some(Path::new(hints))),
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "usage: embedding_baseline ROOT QUERIES [HINTS]",
            ))
        }
    };
    let mut output = BufWriter::new(io::stdout().lock());
    run(Path::new(root), Path::new(queries), hints, &mut output)?;
    output.flush()
}

fn run(
    root: &Path,
    queries: &Path,
    hints: Option<&Path>,
    output: &mut impl Write,
) -> io::Result<()> {
    // macOS prioritizes a root using its supplied spelling as well as its resolved path.
    #[cfg(target_os = "macos")]
    let root = std::path::absolute(root)?;
    #[cfg(not(target_os = "macos"))]
    let root = root.canonicalize()?;
    if !root.metadata()?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "ROOT must be a directory",
        ));
    }

    let queries = fs::read_to_string(queries)?;
    #[cfg(target_os = "macos")]
    let hints = hints.map(fs::read_to_string).transpose()?;
    #[cfg(target_os = "macos")]
    let mut hints = hints
        .as_deref()
        .map(|hints| hint_lines(hints, &queries))
        .transpose()?;
    #[cfg(not(target_os = "macos"))]
    if hints.is_some() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "HINTS is only supported on macOS",
        ));
    }

    for (index, query) in queries.lines().enumerate() {
        #[cfg(target_os = "macos")]
        let folder_hints = hints
            .as_mut()
            .and_then(Iterator::next)
            .and_then(decode_hints);
        #[cfg(not(target_os = "macos"))]
        let query = query.to_owned();
        let roots = vec![root.clone()];
        let mut hits = Vec::new();
        let start = Instant::now();
        #[cfg(target_os = "macos")]
        let search = Search::start_filtered_with_folder_hints(
            SearchQuery::parse(query),
            roots,
            Arc::new(AtomicBool::new(false)),
            FileFilter::All,
            None,
            false,
            folder_hints,
        );
        #[cfg(not(target_os = "macos"))]
        let search = Search::start(query, roots);
        let done_ns = loop {
            match search.try_recv_hit() {
                Ok((kind, entry)) => hits.push(Hit {
                    elapsed_ns: start.elapsed().as_nanos(),
                    kind,
                    path: entry.path,
                }),
                Err(TryRecvError::Empty) => thread::yield_now(),
                Err(TryRecvError::Disconnected) => break start.elapsed().as_nanos(),
            }
        };
        drop(search);

        for Hit {
            elapsed_ns,
            kind,
            path,
        } in hits
        {
            let tier = match kind {
                MatchKind::Exact => "exact",
                MatchKind::Prefix => "prefix",
                MatchKind::Partial => "partial",
            };
            let relative = path.strip_prefix(&root).map_err(io::Error::other)?;
            let relative = relative
                .to_str()
                .filter(|path| !path.contains(['\t', '\r', '\n']))
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "hit path cannot be encoded as TSV",
                    )
                })?;
            #[cfg(windows)]
            let relative = relative.replace('\\', "/");
            writeln!(output, "{index}\t{elapsed_ns}\t{tier}\t{relative}")?;
        }
        writeln!(output, "{index}\t{done_ns}\tdone")?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn hint_lines<'a>(hints: &'a str, queries: &str) -> io::Result<std::str::Lines<'a>> {
    let lines = hints.lines();
    if lines.clone().count() != queries.lines().count() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "HINTS must contain one line per query",
        ));
    }
    if hints.contains('\0') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "HINTS must not contain NUL bytes",
        ));
    }
    Ok(lines)
}

#[cfg(target_os = "macos")]
fn decode_hints(line: &str) -> Option<FolderHints> {
    if line.is_empty() || line.len() >= FolderHints::MAX_BUFFER_BYTES {
        return None;
    }
    let mut bytes = line.replace('\t', "\0").into_bytes();
    bytes.push(0);
    FolderHints::from_bytes(&bytes)
}

#[cfg(test)]
#[path = "../src/test_directory.rs"]
mod test_directory;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use test_directory::private_temp_dir;

    #[test]
    fn reports_native_tiers_and_completes_every_query() {
        let fixture = private_temp_dir();
        let root = fixture.path().join("corpus");
        fs::create_dir_all(root.join("nested")).unwrap();
        for name in [
            "report.txt",
            "nested/report.txt.bak",
            "nested/archived report.txt",
            "unrelated.txt",
        ] {
            fs::write(root.join(name), "").unwrap();
        }
        let queries = fixture.path().join("queries.txt");
        fs::write(&queries, "  REPORT.TXT  \r\nno results expected\r\n").unwrap();

        let mut output = Vec::new();
        run(&root, &queries, None, &mut output).unwrap();
        let output = String::from_utf8(output).unwrap();
        let rows: Vec<_> = output
            .lines()
            .map(|line| line.split('\t').collect::<Vec<_>>())
            .collect();
        assert_eq!(rows.len(), 5);
        assert_eq!(&rows[3][2..], ["done"]);
        assert_eq!(&rows[4][2..], ["done"]);
        assert!(rows[..4].iter().all(|row| row[0] == "0"));
        assert_eq!(rows[4][0], "1");
        let hits: BTreeSet<_> = rows[..3]
            .iter()
            .map(|row| {
                assert_eq!(row.len(), 4);
                (row[2], row[3])
            })
            .collect();
        assert_eq!(
            hits,
            BTreeSet::from([
                ("exact", "report.txt"),
                ("prefix", "nested/report.txt.bak"),
                ("partial", "nested/archived report.txt"),
            ])
        );
        let timestamps: Vec<_> = rows[..4]
            .iter()
            .map(|row| row[1].parse::<u128>().unwrap())
            .collect();
        assert!(timestamps.is_sorted());
        assert!(timestamps[3] > 0);
        assert!(rows[4][1].parse::<u128>().unwrap() > 0);
    }

    #[test]
    fn rejects_a_file_as_the_corpus_root() {
        let fixture = private_temp_dir();
        let file = fixture.path().join("queries.txt");
        fs::write(&file, "query\n").unwrap();
        let mut output = Vec::new();
        let error = run(&file, &file, None, &mut output).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(output.is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn hinted_search_returns_the_same_matches_for_each_query() {
        let fixture = private_temp_dir();
        let root = fixture.path().join("corpus");
        fs::create_dir_all(root.join("nested")).unwrap();
        fs::create_dir_all(root.join("preferred/child")).unwrap();
        for path in [
            "report.txt",
            "nested/report.txt.bak",
            "preferred/child/archived report.txt",
        ] {
            fs::write(root.join(path), "").unwrap();
        }
        let alias = fixture.path().join("alias");
        std::os::unix::fs::symlink(&root, &alias).unwrap();
        let queries = fixture.path().join("queries.txt");
        fs::write(&queries, "report.txt\narchived\n").unwrap();
        let hints = fixture.path().join("hints.txt");
        fs::write(&hints, "preferred/child\tnested\n\n").unwrap();

        let rows = |hints| {
            let mut output = Vec::new();
            run(&alias, &queries, hints, &mut output).unwrap();
            String::from_utf8(output)
                .unwrap()
                .lines()
                .map(|line| {
                    let mut fields = line.split('\t');
                    let index = fields.next().unwrap();
                    let _elapsed_ns = fields.next().unwrap();
                    (index.to_owned(), fields.collect::<Vec<_>>().join("\t"))
                })
                .collect::<BTreeSet<_>>()
        };
        let baseline = rows(None);
        assert_eq!(baseline.len(), 6);
        assert_eq!(rows(Some(hints.as_path())), baseline);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn validates_hint_rows_before_searching() {
        assert!(decode_hints("preferred/child\tnested").is_some());
        assert!(decode_hints("").is_none());
        assert!(hint_lines("nested\n", "first\nsecond\n").is_err());
        assert!(hint_lines("nested\n\nextra\n", "first\nsecond\n").is_err());
        assert!(hint_lines("nested\0preferred\n", "first\n").is_err());
        assert_eq!(
            hint_lines("nested\r\n\r\n", "first\nsecond\n")
                .unwrap()
                .collect::<Vec<_>>(),
            ["nested", ""]
        );
    }
}
