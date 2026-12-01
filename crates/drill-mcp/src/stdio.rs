use std::io::{self, BufRead, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TryRecvError};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::protocol::{self, Action, Protocol, Request};
use crate::{search, CatalogSearch, SearchRequest, SearchResult};

const MAX_INPUT_BYTES: usize = 64 * 1024;
const MAX_OUTPUT_BYTES: usize = 256 * 1024;
const SEARCH_TIMEOUT: Duration = Duration::from_secs(5);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

enum Input {
    Line(Vec<u8>),
    TooLong,
    Unreadable,
}

pub(super) fn run(is_enabled: impl Fn() -> bool, catalog: Option<CatalogSearch>) -> i32 {
    if !is_enabled() {
        return disabled();
    }
    let (sender, receiver) = mpsc::sync_channel(1);
    let input_closed = Arc::new(AtomicBool::new(false));
    let reader_closed = Arc::clone(&input_closed);
    if thread::Builder::new()
        .name("drill-mcp-input".into())
        .spawn(move || {
            read_input(io::stdin().lock(), &sender);
            reader_closed.store(true, Ordering::Release);
        })
        .is_err()
    {
        eprintln!("Drill MCP could not start its input reader.");
        return 1;
    }

    serve(
        receiver,
        &input_closed,
        io::stdout().lock(),
        is_enabled,
        move |request, cancel, deadline| search::run(request, catalog, cancel, deadline),
    )
}

fn disabled() -> i32 {
    eprintln!("Drill MCP is disabled. Enable the local MCP server in Drill settings.");
    1
}

fn read_input(mut reader: impl BufRead, sender: &SyncSender<Input>) {
    loop {
        let input = match read_line(&mut reader) {
            Ok(Some(input)) => input,
            Ok(None) => return,
            Err(_) => {
                let _ = sender.send(Input::Unreadable);
                return;
            }
        };
        if sender.send(input).is_err() {
            return;
        }
    }
}

fn read_line(reader: &mut impl BufRead) -> io::Result<Option<Input>> {
    let mut line = Vec::new();
    let mut too_long = false;
    loop {
        let available = match reader.fill_buf() {
            Err(ref error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if available.is_empty() {
            // A message needs a newline delimiter. Treat a partial final frame as shutdown.
            return Ok(None);
        }
        let newline = available.iter().position(|byte| *byte == b'\n');
        let length = newline.unwrap_or(available.len());
        if !too_long {
            too_long = line.len() + length > MAX_INPUT_BYTES;
            if !too_long {
                line.extend_from_slice(&available[..length]);
            }
        }
        reader.consume(length + usize::from(newline.is_some()));
        if newline.is_some() {
            return Ok(Some(if too_long {
                Input::TooLong
            } else {
                Input::Line(line)
            }));
        }
    }
}

struct ActiveSearch {
    request: Request,
    cancel: Arc<AtomicBool>,
    result: Receiver<Result<SearchResult, String>>,
}

impl Drop for ActiveSearch {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

fn serve(
    input: Receiver<Input>,
    input_closed: &AtomicBool,
    mut output: impl Write,
    is_enabled: impl Fn() -> bool,
    search: impl Fn(SearchRequest, Arc<AtomicBool>, Instant) -> Result<SearchResult, String>
        + Clone
        + Send
        + 'static,
) -> i32 {
    let check_consent = || {
        if is_enabled() {
            Ok(())
        } else {
            Err(disabled())
        }
    };
    let mut protocol = Protocol::default();
    let mut active: Option<ActiveSearch> = None;
    loop {
        // While searching, read notifications and recheck consent even on an idle connection.
        let message = if active.is_some() {
            input.recv_timeout(POLL_INTERVAL)
        } else {
            input.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        if matches!(message, Err(RecvTimeoutError::Disconnected)) {
            return 0;
        }
        if let Err(status) = check_consent() {
            return status;
        }
        let action = match message {
            Ok(Input::Line(line)) => {
                protocol.receive(&line, active.as_ref().map(|search| &search.request.id))
            }
            Ok(Input::TooLong) => Action::Respond(protocol::error(
                Value::Null,
                -32600,
                "MCP input line is too large",
            )),
            Ok(Input::Unreadable) => {
                eprintln!("Drill MCP could not read its input.");
                return 1;
            }
            Err(_) => Action::Ignore,
        };
        let response = match action {
            Action::Ignore => None,
            Action::Respond(response) => Some(response),
            Action::Cancel(id) => {
                if let Some(search) = &active {
                    if search.request.id == id {
                        search.cancel.store(true, Ordering::Release);
                    }
                }
                None
            }
            Action::Search(request, _) if active.is_some() => Some(
                request
                    .tool_error("Drill is already running a search. Try again when it finishes."),
            ),
            Action::Search(request, criteria) => {
                if input_closed.load(Ordering::Acquire) {
                    return 0;
                }
                let (sender, result) = mpsc::sync_channel(1);
                let cancel = Arc::new(AtomicBool::new(false));
                let worker_cancel = Arc::clone(&cancel);
                let worker_search = search.clone();
                let deadline = Instant::now() + SEARCH_TIMEOUT;
                match thread::Builder::new()
                    .name("drill-mcp-search".into())
                    .spawn(move || {
                        let _ = sender.send(worker_search(criteria, worker_cancel, deadline));
                    }) {
                    Ok(_) => {
                        active = Some(ActiveSearch {
                            request,
                            cancel,
                            result,
                        });
                        None
                    }
                    Err(_) => Some(request.tool_error("Drill could not start a search.")),
                }
            }
        };
        if let Some(response) = response {
            if let Err(status) = write_response(&mut output, response, check_consent) {
                return status;
            }
        }
        if let Some(search) = &active {
            if input_closed.load(Ordering::Acquire) {
                return 0;
            }
            let result = match search.result.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Disconnected) => Err("The Drill search did not finish.".into()),
                Err(TryRecvError::Empty) => continue,
            };
            let cancelled = search.cancel.load(Ordering::Acquire);
            let request = search.request.clone();
            active = None;
            if !cancelled {
                let before_send = || {
                    check_consent()?;
                    if input_closed.load(Ordering::Acquire) {
                        Err(0)
                    } else {
                        Ok(())
                    }
                };
                if let Err(status) =
                    write_response(&mut output, request.search_result(result), before_send)
                {
                    return status;
                }
            }
        }
    }
}

fn write_response(
    mut output: impl Write,
    response: Value,
    before_send: impl FnOnce() -> Result<(), i32>,
) -> Result<(), i32> {
    let mut bytes = serde_json::to_vec(&response).expect("JSON-RPC responses are serializable");
    if bytes.len() >= MAX_OUTPUT_BYTES {
        let id = response["id"].clone();
        bytes = serde_json::to_vec(&protocol::error(id, -32603, "MCP response is too large"))
            .expect("JSON-RPC errors are serializable");
    }
    bytes.push(b'\n');
    before_send()?;
    output
        .write_all(&bytes)
        .and_then(|()| output.flush())
        .map_err(|error| {
            if error.kind() == io::ErrorKind::BrokenPipe {
                0
            } else {
                eprintln!("Drill MCP could not write its response.");
                1
            }
        })
}

#[cfg(test)]
#[path = "stdio_tests.rs"]
mod tests;
