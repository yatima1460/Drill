//! Stream the Drill search baseline for a synthetic filename corpus.
//!
//! Usage: embedding_baseline ROOT QUERIES
//! QUERIES contains one UTF-8 search query per line. Output is TSV with a
//! zero-based query index, elapsed nanoseconds, match tier and relative path.
//! Each query ends with a three-column row whose tier field is "done".

#![forbid(unsafe_code)]

use drill_core::{MatchKind, Search};
use std::env;
use std::fs;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::TryRecvError;
use std::thread;
use std::time::Instant;

struct Hit {
    elapsed_ns: u128,
    kind: MatchKind,
    path: PathBuf,
}

fn main() -> io::Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [root, queries] = args.as_slice() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "usage: embedding_baseline ROOT QUERIES",
        ));
    };
    let mut output = BufWriter::new(io::stdout().lock());
    run(Path::new(root), Path::new(queries), &mut output)?;
    output.flush()
}

fn run(root: &Path, queries: &Path, output: &mut impl Write) -> io::Result<()> {
    let root = root.canonicalize()?;
    if !root.metadata()?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "ROOT must be a directory",
        ));
    }

    for (index, query) in fs::read_to_string(queries)?.lines().enumerate() {
        let query = query.to_owned();
        let roots = vec![root.clone()];
        let mut hits = Vec::new();
        let start = Instant::now();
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
        run(&root, &queries, &mut output).unwrap();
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
        let error = run(&file, &file, &mut output).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(output.is_empty());
    }
}
