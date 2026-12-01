use std::io::{BufReader, Cursor};
use std::sync::mpsc::{channel, Sender};

use serde_json::json;

use super::*;
use crate::{SearchHit, SearchStop};

const WAIT: Duration = Duration::from_secs(3);

struct Output(Sender<Value>);

impl Write for Output {
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        assert_eq!(line.last(), Some(&b'\n'));
        self.0.send(serde_json::from_slice(line).unwrap()).unwrap();
        Ok(line.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn call(id: usize) -> Input {
    Input::Line(
        json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                    "io.modelcontextprotocol/clientCapabilities": {}
                },
                "name": "search", "arguments": {"query": "drill"}
            }
        })
        .to_string()
        .into_bytes(),
    )
}

fn wait_for_search_cancellation(
    stop_server: impl FnOnce(SyncSender<Input>, &AtomicBool, &AtomicBool, &Receiver<Value>),
    expected_status: i32,
) {
    let (input_sender, inputs) = mpsc::sync_channel(1);
    let (output_sender, outputs) = channel();
    let (start_sender, started) = channel();
    let (cancel_sender, cancelled) = channel();
    let consent = AtomicBool::new(true);
    let input_closed = AtomicBool::new(false);
    thread::scope(|scope| {
        let server = scope.spawn(|| {
            serve(
                inputs,
                &input_closed,
                Output(output_sender),
                || consent.load(Ordering::Acquire),
                move |_, cancel, deadline| {
                    start_sender.send(()).unwrap();
                    while !cancel.load(Ordering::Acquire) {
                        assert!(Instant::now() < deadline, "worker was never cancelled");
                        thread::sleep(Duration::from_millis(1));
                    }
                    cancel_sender.send(()).unwrap();
                    Ok(SearchResult {
                        hits: vec![SearchHit {
                            name: "Drill".into(),
                            path: "/Drill".into(),
                            is_dir: true,
                        }],
                        stop: SearchStop::Complete,
                    })
                },
            )
        });
        input_sender.send(call(1)).unwrap();
        started.recv_timeout(WAIT).unwrap();
        stop_server(input_sender, &consent, &input_closed, &outputs);
        cancelled.recv_timeout(WAIT).unwrap();
        assert_eq!(server.join().unwrap(), expected_status);
        assert!(
            outputs.try_recv().is_err(),
            "server wrote a cancelled search result"
        );
    });
}

#[test]
fn client_cancel_suppresses_results_and_keeps_stdio_responsive() {
    wait_for_search_cancellation(
        |input, _, _, output| {
            input.send(call(2)).unwrap();
            let busy = output.recv_timeout(WAIT).unwrap();
            assert_eq!(busy["id"], 2);
            assert_eq!(busy["result"]["isError"], true);
            input.send(Input::Line(br#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":1}}"#.to_vec())).unwrap();
            input
                .send(Input::Line(
                    br#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#.to_vec(),
                ))
                .unwrap();
            assert_eq!(output.recv_timeout(WAIT).unwrap()["id"], 3);
        },
        0,
    );
}

#[test]
fn revoked_consent_cancels_without_a_client_message() {
    wait_for_search_cancellation(
        |input, consent, _, output| {
            consent.store(false, Ordering::Release);
            assert!(matches!(
                output.recv_timeout(WAIT),
                Err(RecvTimeoutError::Disconnected)
            ));
            drop(input);
        },
        1,
    );
}

#[test]
fn eof_cancels_active_search() {
    wait_for_search_cancellation(
        |input, _, input_closed, output| {
            input_closed.store(true, Ordering::Release);
            drop(input);
            assert!(matches!(
                output.recv_timeout(WAIT),
                Err(RecvTimeoutError::Disconnected)
            ));
        },
        0,
    );
}

#[test]
fn oversized_frame_is_discarded_up_to_the_next_delimiter() {
    let mut data = vec![b'x'; MAX_INPUT_BYTES + 1];
    data.extend_from_slice(b"\n{}\r\npartial");
    let mut reader = BufReader::with_capacity(7, Cursor::new(data));
    assert!(matches!(
        read_line(&mut reader).unwrap(),
        Some(Input::TooLong)
    ));
    assert!(matches!(read_line(&mut reader).unwrap(), Some(Input::Line(line)) if line == b"{}\r"));
    assert!(read_line(&mut reader).unwrap().is_none());
}

#[test]
fn oversized_response_is_replaced_and_consent_is_checked_before_writing() {
    let message = || json!({"jsonrpc":"2.0","id":3,"result":{"text":"x".repeat(MAX_OUTPUT_BYTES)}});
    let mut output = Vec::new();
    assert_eq!(write_response(&mut output, message(), || Err(1)), Err(1));
    assert!(output.is_empty());
    write_response(&mut output, message(), || Ok(())).unwrap();
    assert!(output.len() < MAX_OUTPUT_BYTES);
    let output: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(output["id"], 3);
    assert_eq!(output["error"]["code"], -32603);
}
