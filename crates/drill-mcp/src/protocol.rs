use serde_json::{json, Map, Value};

use crate::{SearchMode, SearchRequest, SearchResult, SearchStop};

const SEARCH: &str = "search";
const MAX_QUERY_BYTES: usize = 4096;
const DEFAULT_LIMIT: usize = 20;
const MAX_LIMIT: usize = 100;
const LEGACY: &str = "2025-11-25";
const MODERN: &str = "2026-07-28";
const SUPPORTED: [&str; 2] = [MODERN, LEGACY];
const PROTOCOL_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const CLIENT_CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";

#[derive(Default)]
pub(super) struct Protocol {
    legacy: LegacyState,
}

#[derive(Default, PartialEq, Eq)]
enum LegacyState {
    #[default]
    New,
    Initializing,
    Ready,
}

pub(super) enum Action {
    Ignore,
    Respond(Value),
    Cancel(Value),
    Search(Request, SearchRequest),
}

#[derive(Clone)]
pub(super) struct Request {
    pub id: Value,
    modern: bool,
}

impl Request {
    fn complete(self, mut result: Value) -> Value {
        if self.modern {
            result["resultType"] = json!("complete");
            result["_meta"] = json!({"io.modelcontextprotocol/serverInfo": server_info()});
        }
        json!({"jsonrpc": "2.0", "id": self.id, "result": result})
    }

    pub fn tool_error(self, message: impl Into<String>) -> Value {
        self.complete(json!({
            "content": [{"type": "text", "text": message.into()}],
            "isError": true
        }))
    }

    pub fn search_result(self, result: Result<SearchResult, String>) -> Value {
        let result = match result {
            Ok(result) => result,
            Err(message) => return self.tool_error(message),
        };
        let hits: Vec<_> = result
            .hits
            .into_iter()
            .map(|hit| json!({"name": hit.name, "path": hit.path, "isDir": hit.is_dir}))
            .collect();
        let stop_reason = match result.stop {
            SearchStop::Complete => "complete",
            SearchStop::Limit => "limit",
            SearchStop::Timeout => "timeout",
        };
        let data = json!({"results": hits, "stopReason": stop_reason});
        self.complete(json!({
            "content": [{"type": "text", "text": data.to_string()}],
            "structuredContent": data,
            "isError": false
        }))
    }
}

impl Protocol {
    pub fn receive(&mut self, line: &[u8], active_id: Option<&Value>) -> Action {
        let Ok(message) = serde_json::from_slice::<Value>(line) else {
            return Action::Respond(error(Value::Null, -32700, "Parse error"));
        };
        let id = message.get("id");
        if active_id.is_some() && id == active_id {
            // A second reply with this ID could be mistaken for the pending search result.
            return Action::Ignore;
        }
        if message["jsonrpc"] != "2.0" {
            return Action::Respond(error(message["id"].clone(), -32600, "Invalid request"));
        }
        let Some(method) = message["method"].as_str() else {
            if message.get("result").is_some() || message.get("error").is_some() {
                return Action::Ignore;
            }
            return Action::Respond(error(message["id"].clone(), -32600, "Invalid request"));
        };
        let params = message.get("params");
        let Some(id) = id else {
            return self.notification(method, params);
        };
        if !is_request_id(id) {
            return Action::Respond(error(Value::Null, -32600, "Invalid request ID"));
        }
        if params.is_some_and(|params| !params.is_object()) {
            return Action::Respond(error(id.clone(), -32602, "Expected a params object"));
        }
        let params = params.unwrap_or(&Value::Null);
        let meta = &params["_meta"];
        let modern = method == "server/discover"
            || meta.get(PROTOCOL_VERSION).is_some()
            || meta.get(CLIENT_CAPABILITIES).is_some();
        if modern {
            if let Some(response) = validate_modern_meta(id, meta) {
                return Action::Respond(response);
            }
        } else if method == "initialize" {
            return Action::Respond(self.initialize(id.clone(), params));
        } else if method != "ping" && self.legacy != LegacyState::Ready {
            return Action::Respond(error(
                id.clone(),
                -32602,
                "Initialize the MCP session or supply per-request protocol metadata",
            ));
        }

        let request = Request {
            id: id.clone(),
            modern,
        };
        match method {
            "server/discover" => Action::Respond(request.complete(json!({
                "supportedVersions": SUPPORTED,
                "capabilities": {"tools": {}}
            }))),
            "ping" => Action::Respond(request.complete(json!({}))),
            "tools/list" if params.get("cursor").is_some() => {
                Action::Respond(error(request.id, -32602, "Invalid cursor"))
            }
            "tools/list" => Action::Respond(request.complete(json!({"tools": [search_tool()]}))),
            "tools/call" => call_tool(request, params),
            _ => Action::Respond(error(request.id, -32601, "Method not found")),
        }
    }

    fn initialize(&mut self, id: Value, params: &Value) -> Value {
        if self.legacy != LegacyState::New {
            return error(id, -32600, "The MCP session has already been initialized");
        }
        if !params["protocolVersion"].is_string()
            || !params["capabilities"].is_object()
            || !params["clientInfo"]["name"].is_string()
            || !params["clientInfo"]["version"].is_string()
        {
            return error(id, -32602, "Invalid initialize parameters");
        }
        self.legacy = LegacyState::Initializing;
        Request { id, modern: false }.complete(json!({
            "protocolVersion": LEGACY,
            "capabilities": {"tools": {}},
            "serverInfo": server_info()
        }))
    }

    fn notification(&mut self, method: &str, params: Option<&Value>) -> Action {
        if params.is_some_and(|params| !params.is_object()) {
            return Action::Ignore;
        }
        match method {
            "notifications/initialized" if self.legacy == LegacyState::Initializing => {
                self.legacy = LegacyState::Ready;
            }
            "notifications/cancelled" => {
                if let Some(id) = params.and_then(|params| params.get("requestId")) {
                    if is_request_id(id) {
                        return Action::Cancel(id.clone());
                    }
                }
            }
            _ => {}
        }
        Action::Ignore
    }
}

fn is_request_id(value: &Value) -> bool {
    value.is_string() || value.is_i64() || value.is_u64()
}

fn server_info() -> Value {
    json!({"name": "drill", "version": env!("CARGO_PKG_VERSION")})
}

fn validate_modern_meta(id: &Value, meta: &Value) -> Option<Value> {
    let Some(version) = meta[PROTOCOL_VERSION].as_str() else {
        return Some(error(
            id.clone(),
            -32602,
            "Missing protocol version in params._meta",
        ));
    };
    if version != MODERN {
        return Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": -32022,
                "message": "Unsupported protocol version",
                "data": {"supported": SUPPORTED, "requested": version}
            }
        }));
    }
    if !meta[CLIENT_CAPABILITIES].is_object() {
        return Some(error(
            id.clone(),
            -32602,
            "Missing client capabilities in params._meta",
        ));
    }
    None
}

pub(super) fn error(id: Value, code: i32, message: &str) -> Value {
    let mut response = json!({"jsonrpc": "2.0", "error": {"code": code, "message": message}});
    if is_request_id(&id) {
        response["id"] = id;
    }
    response
}

fn search_tool() -> Value {
    json!({
        "name": SEARCH,
        "description": "Search local file names or installed applications using Drill. Returns names and paths.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "query": {"type": "string", "minLength": 1, "maxLength": MAX_QUERY_BYTES,
                    "description": "A nonblank Drill query, up to 4096 UTF-8 bytes."},
                "mode": {"type": "string", "enum": ["files", "apps"], "default": "files"},
                "limit": {"type": "integer", "minimum": 1, "maximum": MAX_LIMIT, "default": DEFAULT_LIMIT}
            },
            "required": ["query"],
            "additionalProperties": false
        },
        "outputSchema": {
            "type": "object",
            "properties": {
                "results": {
                    "type": "array",
                    "maxItems": MAX_LIMIT,
                    "items": {
                        "type": "object",
                        "properties": {
                            "name": {"type": "string"},
                            "path": {"type": "string"},
                            "isDir": {"type": "boolean"}
                        },
                        "required": ["name", "path", "isDir"]
                    }
                },
                "stopReason": {"enum": ["complete", "limit", "timeout"]}
            },
            "required": ["results", "stopReason"]
        },
        "annotations": {
            "readOnlyHint": true,
            "destructiveHint": false,
            "idempotentHint": true,
            "openWorldHint": false
        }
    })
}

fn call_tool(request: Request, params: &Value) -> Action {
    if params["name"] != SEARCH {
        return Action::Respond(error(request.id, -32602, "Unknown tool"));
    }
    let Some(arguments) = params["arguments"].as_object() else {
        return Action::Respond(error(request.id, -32602, "Expected an arguments object"));
    };
    match search_request(arguments) {
        Ok(search) => Action::Search(request, search),
        Err(message) => Action::Respond(request.tool_error(message)),
    }
}

fn search_request(arguments: &Map<String, Value>) -> Result<SearchRequest, &'static str> {
    if arguments
        .keys()
        .any(|key| !matches!(key.as_str(), "query" | "mode" | "limit"))
    {
        return Err("Search accepts only query, mode, and limit");
    }
    let query = arguments
        .get("query")
        .and_then(Value::as_str)
        .filter(|query| query.len() <= MAX_QUERY_BYTES && !query.trim().is_empty())
        .ok_or("Query must be a nonblank string of at most 4096 UTF-8 bytes")?;
    let mode = match arguments.get("mode").map(Value::as_str) {
        None | Some(Some("files")) => SearchMode::Files,
        Some(Some("apps")) => SearchMode::Apps,
        _ => return Err("Mode must be files or apps"),
    };
    let limit = match arguments.get("limit") {
        None => DEFAULT_LIMIT,
        Some(limit) => limit
            .as_u64()
            .filter(|limit| (1..=MAX_LIMIT as u64).contains(limit))
            .ok_or("Limit must be an integer from 1 to 100")? as usize,
    };
    Ok(SearchRequest {
        query: query.to_owned(),
        mode,
        limit,
    })
}

#[cfg(test)]
#[path = "protocol_tests.rs"]
mod tests;
