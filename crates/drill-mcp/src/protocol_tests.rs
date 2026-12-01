use super::*;

fn receive(protocol: &mut Protocol, message: Value) -> Action {
    protocol.receive(message.to_string().as_bytes(), None)
}

fn response(action: Action) -> Value {
    let Action::Respond(value) = action else {
        panic!("expected a response")
    };
    value
}

fn request(id: &str, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

fn modern_meta(version: &str) -> Value {
    json!({"_meta": {PROTOCOL_VERSION: version, CLIENT_CAPABILITIES: {}}})
}

#[test]
fn legacy_search_requires_completed_handshake() {
    let mut protocol = Protocol::default();
    let listing = request("list", "tools/list", json!({}));
    assert_eq!(
        response(receive(&mut protocol, listing.clone()))["error"]["code"],
        -32602
    );
    let initialized = response(receive(
        &mut protocol,
        request(
            "init",
            "initialize",
            json!({
                "protocolVersion": "2025-11-25", "capabilities": {},
                "clientInfo": {"name": "fixture", "version": "1"}
            }),
        ),
    ));
    assert_eq!(initialized["result"]["protocolVersion"], LEGACY);
    assert!(initialized["result"]["resultType"].is_null());
    assert_eq!(
        response(receive(&mut protocol, listing.clone()))["error"]["code"],
        -32602
    );
    assert!(matches!(
        receive(
            &mut protocol,
            json!({"jsonrpc":"2.0", "method":"notifications/initialized"})
        ),
        Action::Ignore
    ));
    let listing = response(receive(&mut protocol, listing));
    assert_eq!(listing["id"], "list");
    let tools = listing["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], SEARCH);
    assert_eq!(tools[0]["annotations"]["readOnlyHint"], true);
}

#[test]
fn modern_discovery_and_metadata_are_independent_of_initialization() {
    let mut protocol = Protocol::default();
    let discovery = response(receive(
        &mut protocol,
        request("discover", "server/discover", modern_meta(MODERN)),
    ));
    assert_eq!(
        discovery["result"]["supportedVersions"],
        json!([MODERN, LEGACY])
    );
    assert_eq!(discovery["result"]["capabilities"]["tools"], json!({}));
    let ping = response(receive(
        &mut protocol,
        request("ping", "ping", modern_meta(MODERN)),
    ));
    assert_eq!(ping["result"]["resultType"], "complete");
    assert_eq!(
        ping["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "drill"
    );
    let unsupported = response(receive(
        &mut protocol,
        request("old", "tools/list", modern_meta("2030-01-01")),
    ));
    assert_eq!(unsupported["error"]["code"], -32022);
    assert_eq!(
        unsupported["error"]["data"]["supported"],
        json!([MODERN, LEGACY])
    );
    let missing = response(receive(
        &mut protocol,
        request(
            "missing",
            "tools/list",
            json!({
                "_meta": {PROTOCOL_VERSION: MODERN}
            }),
        ),
    ));
    assert_eq!(missing["error"]["code"], -32602);
}

#[test]
fn search_accepts_only_bounded_arguments() {
    let mut protocol = Protocol::default();
    let call = |arguments| {
        let mut params = modern_meta(MODERN);
        params["name"] = json!(SEARCH);
        params["arguments"] = arguments;
        request("search", "tools/call", params)
    };
    let query_at_limit = "é".repeat(MAX_QUERY_BYTES / 2);
    let Action::Search(request, criteria) =
        receive(&mut protocol, call(json!({"query": query_at_limit})))
    else {
        panic!("expected a search");
    };
    assert_eq!(criteria.query, query_at_limit);
    assert_eq!(criteria.mode, SearchMode::Files);
    assert_eq!(criteria.limit, DEFAULT_LIMIT);
    let result = request.search_result(Ok(SearchResult {
        hits: vec![crate::SearchHit {
            name: "Drill".into(),
            path: "/Drill".into(),
            is_dir: true,
        }],
        stop: SearchStop::Limit,
    }));
    let structured = &result["result"]["structuredContent"];
    assert_eq!(structured["stopReason"], "limit");
    assert_eq!(structured["results"][0]["isDir"], true);
    let text = result["result"]["content"][0]["text"].as_str().unwrap();
    assert_eq!(serde_json::from_str::<Value>(text).unwrap(), *structured);
    for arguments in [
        json!({"query": "é".repeat(MAX_QUERY_BYTES / 2 + 1)}),
        json!({"query": " \t\r\n"}),
        json!({"query": "drill", "limit": 0}),
        json!({"query": "drill", "limit": 101}),
        json!({"query": "drill", "limit": 1.5}),
        json!({"query": "drill", "mode": "everything"}),
        json!({"query": "drill", "roots": ["/"]}),
    ] {
        assert_eq!(
            response(receive(&mut protocol, call(arguments)))["result"]["isError"],
            true
        );
    }
}

#[test]
fn invalid_messages_and_notifications_do_not_start_searches() {
    let mut protocol = Protocol::default();
    let parse_error = response(protocol.receive(b"not JSON", None));
    assert_eq!(parse_error["error"]["code"], -32700);
    assert!(parse_error.get("id").is_none());
    assert_eq!(
        response(protocol.receive(b"[]", None))["error"]["code"],
        -32600
    );
    assert_eq!(
        response(protocol.receive(br#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#, None))
            ["error"]["code"],
        -32600
    );
    let invalid_envelope =
        response(protocol.receive(br#"{"jsonrpc":"1.0","id":"known","method":"ping"}"#, None));
    assert_eq!(invalid_envelope["error"]["code"], -32600);
    assert_eq!(invalid_envelope["id"], "known");
    assert!(matches!(
        protocol.receive(br#"{"jsonrpc":"2.0","method":"tools/call"}"#, None),
        Action::Ignore
    ));
    assert!(matches!(
        protocol.receive(
            br#"{"jsonrpc":"2.0","id":"pending","method":"ping"}"#,
            Some(&json!("pending"))
        ),
        Action::Ignore
    ));
    let cancel = protocol.receive(
        br#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"pending"}}"#,
        None,
    );
    assert!(matches!(cancel, Action::Cancel(id) if id == "pending"));
    let mut params = modern_meta(MODERN);
    params["name"] = json!("read_file");
    assert_eq!(
        response(receive(
            &mut protocol,
            request("unknown", "tools/call", params)
        ))["error"]["code"],
        -32602
    );
}
