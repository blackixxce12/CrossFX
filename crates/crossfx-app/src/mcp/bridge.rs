//! The stdio bridge (`crossfx --mcp`): newline-delimited JSON-RPC 2.0 on stdin/stdout.
//!
//! Only protocol framing and argument validation happen here; every valid `tools/call` is sent
//! to the running CrossFX over its existing protected control channel ([`crate::ipc`]), one
//! connection per call. The bridge never opens a window, never takes the single-instance lock,
//! never reads settings and never starts CrossFX itself. stdout carries protocol lines alone;
//! diagnostics go to stderr.

use super::schema;
use super::{MAX_LINE_BYTES, MCP_CALL_TIMEOUT, McpError, McpErrorCode, McpOp, clean_text};
use serde_json::{Value, json};
use std::io::{self, BufRead, BufReader, Write};

/// JSON-RPC error codes used by the bridge.
const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const NOT_INITIALIZED: i64 = -32002;

/// Run the bridge on this process's stdin/stdout and return the process exit code.
///
/// Nothing but protocol lines ever reaches stdout; diagnostics go to stderr. Release builds use
/// `panic = "abort"`, so a panic in the bridge is not caught here.
#[must_use]
pub fn run() -> i32 {
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn"))
        .target(env_logger::Target::Stderr)
        .try_init();
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut input = BufReader::new(stdin.lock());
    let mut output = stdout.lock();
    let version = crate::crash_test::display_version();
    let mut call = |op: &McpOp| -> io::Result<crate::ipc::Response> {
        let path = crate::ipc::default_control_path()?;
        crate::ipc::mcp_call(&path, op, MCP_CALL_TIMEOUT)
    };
    serve_io(&mut input, &mut output, &version, &mut call)
}

/// Serve JSON-RPC lines on `input` and write protocol lines to `output`, sending each valid
/// operation to `call`. Returns 0 on end of input or when `output` stops taking lines, 1 when
/// `input` fails to read.
///
/// Generic over the streams and the remote call so protocol tests run entirely in memory.
pub fn serve_io<R: BufRead, W: Write>(
    input: &mut R,
    output: &mut W,
    version: &str,
    call: &mut dyn FnMut(&McpOp) -> io::Result<crate::ipc::Response>,
) -> i32 {
    let mut session = Session {
        version: version.to_owned(),
        initialized: false,
        protocol: schema::DEFAULT_VERSION.to_owned(),
    };
    loop {
        match read_line_limited(input, MAX_LINE_BYTES) {
            Ok(LineRead::Eof) => return 0,
            Ok(LineRead::TooLong) => {
                let response = error_response(
                    Value::Null,
                    INVALID_REQUEST,
                    "Invalid Request: the line is longer than 1 MiB",
                );
                if !write_json_line(output, &response) {
                    return 0;
                }
            }
            Ok(LineRead::Line(mut bytes)) => {
                if bytes.last() == Some(&b'\r') {
                    bytes.pop();
                }
                if bytes.iter().all(u8::is_ascii_whitespace) {
                    continue;
                }
                let response = match serde_json::from_slice::<Value>(&bytes) {
                    Ok(value) => handle_message(&value, &mut session, call),
                    Err(_) => Some(error_response(Value::Null, PARSE_ERROR, "Parse error")),
                };
                if let Some(response) = response
                    && !write_json_line(output, &response)
                {
                    return 0;
                }
            }
            Err(error) => {
                eprintln!("crossfx --mcp: could not read input: {error}");
                return 1;
            }
        }
    }
}

struct Session {
    /// The build version reported in `serverInfo.version`.
    version: String,
    initialized: bool,
    /// The protocol version negotiated by `initialize`.
    protocol: String,
}

enum LineRead {
    Line(Vec<u8>),
    TooLong,
    Eof,
}

/// Read one line up to `limit` bytes (excluding the newline). A longer line is drained through
/// its newline and reported as [`LineRead::TooLong`] so the caller can answer once and go on.
fn read_line_limited<R: BufRead>(input: &mut R, limit: usize) -> io::Result<LineRead> {
    let mut line = Vec::new();
    let mut overlong = false;
    loop {
        let (consumed, found_newline, reached_eof) = {
            let available = input.fill_buf()?;
            if available.is_empty() {
                (0, false, true)
            } else if let Some(at) = available.iter().position(|&b| b == b'\n') {
                let chunk = &available[..at];
                if !overlong {
                    if line.len().saturating_add(chunk.len()) > limit {
                        overlong = true;
                        line.clear();
                    } else {
                        line.extend_from_slice(chunk);
                    }
                }
                (at + 1, true, false)
            } else {
                let chunk = available;
                if !overlong {
                    if line.len().saturating_add(chunk.len()) > limit {
                        overlong = true;
                        line.clear();
                    } else {
                        line.extend_from_slice(chunk);
                    }
                }
                (chunk.len(), false, false)
            }
        };
        if consumed > 0 {
            input.consume(consumed);
        }
        if found_newline {
            return Ok(if overlong {
                LineRead::TooLong
            } else {
                LineRead::Line(line)
            });
        }
        if reached_eof {
            if overlong {
                return Ok(LineRead::TooLong);
            }
            return Ok(if line.is_empty() {
                LineRead::Eof
            } else {
                LineRead::Line(line)
            });
        }
    }
}

fn write_json_line(output: &mut impl Write, value: &Value) -> bool {
    let mut text = match serde_json::to_string(value) {
        Ok(text) => text,
        Err(_) => return false,
    };
    text.push('\n');
    output
        .write_all(text.as_bytes())
        .and_then(|()| output.flush())
        .is_ok()
}

fn result_response(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn error_response(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {"code": code, "message": message.into()},
    })
}

fn valid_id(value: &Value) -> bool {
    matches!(value, Value::Null | Value::String(_) | Value::Number(_))
}

fn id_of(object: &serde_json::Map<String, Value>) -> Value {
    object
        .get("id")
        .filter(|value| valid_id(value))
        .cloned()
        .unwrap_or(Value::Null)
}

fn handle_message(
    value: &Value,
    session: &mut Session,
    call: &mut dyn FnMut(&McpOp) -> io::Result<crate::ipc::Response>,
) -> Option<Value> {
    let Some(object) = value.as_object() else {
        return Some(error_response(
            Value::Null,
            INVALID_REQUEST,
            "Invalid Request: expected a JSON object",
        ));
    };
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Some(error_response(
            id_of(object),
            INVALID_REQUEST,
            "Invalid Request: jsonrpc must be \"2.0\"",
        ));
    }
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        return Some(error_response(
            id_of(object),
            INVALID_REQUEST,
            "Invalid Request: method must be a string",
        ));
    };
    if let Some(id_value) = object.get("id")
        && !valid_id(id_value)
    {
        return Some(error_response(
            Value::Null,
            INVALID_REQUEST,
            "Invalid Request: id must be a string, a number or null",
        ));
    }
    // A message without an id is a notification: it never receives a response.
    if !object.contains_key("id") {
        return None;
    }
    let id = object.get("id").cloned().unwrap_or(Value::Null);
    let params = object.get("params");

    match method {
        "initialize" => {
            let requested = match params {
                None | Some(Value::Null) => None,
                Some(Value::Object(params)) => match params.get("protocolVersion") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(version)) => Some(version.as_str()),
                    Some(_) => {
                        return Some(error_response(
                            id,
                            INVALID_PARAMS,
                            "Invalid params: protocolVersion must be a string",
                        ));
                    }
                },
                Some(_) => {
                    return Some(error_response(
                        id,
                        INVALID_PARAMS,
                        "Invalid params: initialize expects an object",
                    ));
                }
            };
            let protocol = schema::negotiate_version(requested);
            session.initialized = true;
            protocol.clone_into(&mut session.protocol);
            Some(result_response(
                id,
                json!({
                    "protocolVersion": protocol,
                    "capabilities": {"tools": {"listChanged": false}},
                    "serverInfo": {
                        "name": "crossfx",
                        "title": "CrossFX",
                        "version": session.version,
                    },
                    "instructions": schema::INSTRUCTIONS,
                }),
            ))
        }
        "ping" => Some(result_response(id, json!({}))),
        // Legacy fallback: dual-era clients try the modern discovery method first and fall back
        // to initialize when it answers "method not found".
        "server/discover" => Some(error_response(
            id,
            METHOD_NOT_FOUND,
            "Method not found: crossfx speaks the initialize-based MCP protocol",
        )),
        "tools/list" => {
            if !session.initialized {
                return Some(error_response(
                    id,
                    NOT_INITIALIZED,
                    "Server not initialized: send initialize first",
                ));
            }
            Some(result_response(id, json!({"tools": schema::tools()})))
        }
        "tools/call" => {
            if !session.initialized {
                return Some(error_response(
                    id,
                    NOT_INITIALIZED,
                    "Server not initialized: send initialize first",
                ));
            }
            Some(call_tool(id, params, session, call))
        }
        other => Some(error_response(
            id,
            METHOD_NOT_FOUND,
            format!("Method not found: {}", clean_text(other)),
        )),
    }
}

fn call_tool(
    id: Value,
    params: Option<&Value>,
    session: &Session,
    call: &mut dyn FnMut(&McpOp) -> io::Result<crate::ipc::Response>,
) -> Value {
    let Some(params) = params.and_then(Value::as_object) else {
        return error_response(
            id,
            INVALID_PARAMS,
            "Invalid params: tools/call expects an object",
        );
    };
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return error_response(
            id,
            INVALID_PARAMS,
            "Invalid params: tools/call requires a tool name",
        );
    };
    if !schema::known_tool(name) {
        return error_response(
            id,
            INVALID_PARAMS,
            format!("Unknown tool: {}", clean_text(name)),
        );
    }
    let arguments = match params.get("arguments") {
        None | Some(Value::Null) => json!({}),
        Some(arguments) => arguments.clone(),
    };
    let result = match schema::parse_tool(name, &arguments) {
        Err(error) => tool_error(&error, &session.protocol),
        Ok(op) => match call(&op) {
            Ok(response) => remote_result(&response, &session.protocol),
            Err(error) => {
                log::warn!("crossfx --mcp: control channel call failed: {error}");
                tool_error(&classify_io_error(&error), &session.protocol)
            }
        },
    };
    result_response(id, result)
}

/// Turn the running CrossFX's response frame into a `tools/call` result.
fn remote_result(response: &crate::ipc::Response, protocol: &str) -> Value {
    if response.v == 2 {
        return match &response.mcp {
            Some(result) if result.ok => {
                let value = result.value.clone().unwrap_or_else(|| json!({}));
                let payload = if value.is_object() {
                    value
                } else {
                    json!({"value": value})
                };
                tool_result(&payload, false, protocol)
            }
            Some(result) => {
                let error = result.error.clone().unwrap_or_else(|| {
                    McpError::internal("CrossFX returned an error without details.")
                });
                tool_error(&error, protocol)
            }
            None => tool_error(
                &McpError::internal("CrossFX returned an invalid control protocol reply."),
                protocol,
            ),
        };
    }
    if response.v == crate::ipc::PROTOCOL_VERSION {
        let stderr = response.stderr.trim();
        // A CrossFX from before 1.2.0 refuses the frame's version; a later one that does not know
        // the operation, by its reader's own words ("unknown variant").
        let error = if stderr.contains("control protocol")
            || stderr.contains("speaks v")
            || stderr.contains("unknown variant")
        {
            McpError::internal(
                "The running CrossFX is older than this bridge; update and restart CrossFX.",
            )
        } else if !stderr.is_empty() {
            McpError::refused(clean_text(stderr))
        } else {
            McpError::internal("CrossFX returned an invalid control protocol reply.")
        };
        return tool_error(&error, protocol);
    }
    tool_error(
        &McpError::internal("CrossFX returned an unsupported control protocol reply."),
        protocol,
    )
}

fn tool_error(error: &McpError, protocol: &str) -> Value {
    let payload = json!({"error": error});
    tool_result(&payload, true, protocol)
}

fn tool_result(payload: &Value, is_error: bool, protocol: &str) -> Value {
    let text = serde_json::to_string(payload).unwrap_or_else(|_| "{}".to_owned());
    let mut result = json!({
        "content": [{"type": "text", "text": text}],
        "isError": is_error,
    });
    if schema::uses_structured_content(protocol)
        && let Some(object) = result.as_object_mut()
    {
        object.insert("structuredContent".to_owned(), payload.clone());
    }
    result
}

/// Turn an input/output error from the control channel into the structured error the assistant
/// sees. The caller logs the raw operating-system text to the stderr log; it never reaches the
/// tool result.
fn classify_io_error(error: &io::Error) -> McpError {
    match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => McpError::new(
            McpErrorCode::NotRunning,
            "CrossFX is not running. Start CrossFX and try again.",
        ),
        io::ErrorKind::PermissionDenied => McpError::refused(
            "CrossFX's control channel is unavailable (it belongs to another user or to a \
             low-integrity process).",
        ),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => McpError::timeout(
            "CrossFX did not answer in time; the change may or may not have been applied.",
        ),
        io::ErrorKind::ConnectionReset
        | io::ErrorKind::ConnectionAborted
        | io::ErrorKind::BrokenPipe
        | io::ErrorKind::UnexpectedEof => McpError::timeout(
            "CrossFX closed the control channel before answering; the change may or may not \
             have been applied.",
        ),
        io::ErrorKind::InvalidInput => {
            McpError::invalid("The request was too large for CrossFX's control channel.")
        }
        _ => McpError::internal("Could not reach the running CrossFX over its control channel."),
    }
}

/// The error message for a client that calls before `initialize` (`-32002`).
pub const NOT_INITIALIZED_MESSAGE: &str = "Server not initialized: send initialize first";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::Response;
    use crate::mcp::McpResult;
    use std::io::Cursor;

    type Handler = Box<dyn FnMut(&McpOp) -> io::Result<Response>>;

    fn serve(input: &str, handler: &mut Handler) -> (i32, Vec<Value>) {
        let mut output = Vec::new();
        let mut reader = Cursor::new(input.as_bytes().to_vec());
        let code = serve_io(&mut reader, &mut output, "1.2.0", &mut **handler);
        let text = String::from_utf8(output).expect("UTF-8 stdout");
        assert!(
            text.is_empty() || text.ends_with('\n'),
            "stdout must be whole lines"
        );
        let values = text
            .lines()
            .map(|line| {
                serde_json::from_str(line)
                    .unwrap_or_else(|e| panic!("stdout line is not JSON: {e}: {line}"))
            })
            .collect();
        (code, values)
    }

    fn ok_handler() -> Handler {
        Box::new(|op| {
            let value = match op {
                McpOp::GetStatus => json!({"power": true, "version": "1.2.0"}),
                McpOp::ListPresets => json!({"presets": [{"name": "Rock"}]}),
                McpOp::SelectPreset { preset } => json!({"preset": preset}),
                _ => json!({"ok": true}),
            };
            Ok(Response::mcp_result(McpResult::ok(value)))
        })
    }

    fn init_lines() -> String {
        [
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}}}).to_string(),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(),
        ]
        .join("\n")
            + "\n"
    }

    #[test]
    fn initialize_negotiates_every_supported_version_and_answers_unknown_with_newest() {
        for version in schema::supported_versions() {
            let input = format!(
                "{}\n",
                json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": version}})
            );
            let (code, lines) = serve(&input, &mut ok_handler());
            assert_eq!(code, 0);
            assert_eq!(lines.len(), 1);
            assert_eq!(lines[0]["result"]["protocolVersion"], *version);
            assert_eq!(
                lines[0]["result"]["capabilities"]["tools"]["listChanged"],
                false
            );
            assert_eq!(lines[0]["result"]["serverInfo"]["name"], "crossfx");
            assert_eq!(lines[0]["result"]["serverInfo"]["title"], "CrossFX");
            assert_eq!(lines[0]["result"]["serverInfo"]["version"], "1.2.0");
            assert!(
                lines[0]["result"]["instructions"]
                    .as_str()
                    .unwrap()
                    .contains("network port")
            );
        }
        let input = r#"{"jsonrpc":"2.0","id":"a","method":"initialize","params":{"protocolVersion":"2026-07-28"}}
"#;
        let (_, lines) = serve(input, &mut ok_handler());
        assert_eq!(lines[0]["result"]["protocolVersion"], "2025-11-25");
        assert_eq!(lines[0]["id"], "a");
    }

    #[test]
    fn notifications_get_no_reply_and_ping_and_server_discover_answer() {
        let input = concat!(
            "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
            "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/cancelled\",\"params\":{\"requestId\":4}}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":0,\"method\":\"ping\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"server/discover\"}\n",
        );
        let (code, lines) = serve(input, &mut ok_handler());
        assert_eq!(code, 0);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["id"], 0);
        assert_eq!(lines[0]["result"], json!({}));
        assert_eq!(lines[1]["error"]["code"], -32601);
    }

    #[test]
    fn tools_list_has_twelve_tools_in_order_and_works_before_any_call() {
        let input = init_lines() + "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}\n";
        let (_, lines) = serve(&input, &mut ok_handler());
        let tools = lines[1]["result"]["tools"].as_array().expect("tools");
        assert_eq!(tools.len(), 12);
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, schema::tool_names());
    }

    #[test]
    fn methods_before_initialize_answer_not_initialized() {
        let input = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"get_status\",\"arguments\":{}}}\n",
        );
        let (_, lines) = serve(input, &mut ok_handler());
        for line in &lines {
            assert_eq!(line["error"]["code"], -32002);
        }
        // After initialize both work.
        let input = init_lines()
            + "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"get_status\",\"arguments\":{}}}\n";
        let (_, lines) = serve(&input, &mut ok_handler());
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1]["result"]["isError"], false);
    }

    #[test]
    fn tools_call_unknown_tool_and_unknown_method_are_json_rpc_errors_and_bad_args_are_tool_errors()
    {
        let input = init_lines()
            + concat!(
                "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"no/such\"}\n",
                "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"no_such_tool\",\"arguments\":{}}}\n",
                "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"set_master_gain\",\"arguments\":{\"db\":99}}}\n",
                "{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/call\",\"params\":{\"name\":\"get_status\",\"arguments\":\"x\"}}\n",
            );
        let (_, lines) = serve(&input, &mut ok_handler());
        assert_eq!(lines[1]["error"]["code"], -32601);
        assert_eq!(lines[2]["error"]["code"], -32602);
        assert_eq!(lines[3]["result"]["isError"], true);
        assert_eq!(
            lines[3]["result"]["structuredContent"]["error"]["code"],
            "invalid"
        );
        assert_eq!(lines[4]["result"]["isError"], true);
    }

    #[test]
    fn bad_json_batches_and_unknown_ids_keep_the_loop_going() {
        let input = concat!(
            "{oops\n",
            "[{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}]\n",
            "{\"jsonrpc\":\"1.0\",\"id\":1,\"method\":\"ping\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":\"str-id\",\"method\":\"ping\"}\n",
            "\n   \n",
        );
        let (code, lines) = serve(input, &mut ok_handler());
        assert_eq!(code, 0);
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0]["error"]["code"], -32700);
        assert!(lines[0]["id"].is_null());
        assert_eq!(lines[1]["error"]["code"], -32600);
        assert_eq!(lines[2]["error"]["code"], -32600);
        assert_eq!(lines[3]["id"], "str-id");
        assert_eq!(lines[3]["result"], json!({}));
    }

    #[test]
    fn a_line_over_one_mebibyte_is_refused_and_drained_before_the_next_message() {
        let mut input = String::new();
        input.push_str("{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\",\"x\":\"");
        input.push_str(&"a".repeat(MAX_LINE_BYTES + 10));
        input.push_str("\"}\n{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}\n");
        let (_, lines) = serve(&input, &mut ok_handler());
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["error"]["code"], -32600);
        assert_eq!(lines[1]["id"], 2);
        assert_eq!(lines[1]["result"], json!({}));
    }

    #[test]
    fn structured_content_appears_only_from_2025_06_18_on_and_names_round_trip() {
        let old = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2024-11-05\"}}\n{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"get_status\",\"arguments\":{}}}\n";
        let (_, lines) = serve(old, &mut ok_handler());
        assert!(lines[1]["result"].get("structuredContent").is_none());
        assert_eq!(lines[1]["result"]["content"][0]["type"], "text");
        let text = lines[1]["result"]["content"][0]["text"].as_str().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(text).unwrap(),
            json!({"power": true, "version": "1.2.0"})
        );

        let new = init_lines()
            + "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"set_master_gain\",\"arguments\":{\"db\":-3}}}\n";
        let (_, lines) = serve(&new, &mut ok_handler());
        assert_eq!(lines[1]["result"]["structuredContent"], json!({"ok": true}));

        // Cyrillic and emoji preset names survive validation and reach the remote call unchanged.
        let seen = std::rc::Rc::new(std::cell::RefCell::new(None::<McpOp>));
        let seen_in_handler = std::rc::Rc::clone(&seen);
        let mut handler: Handler = Box::new(move |op| {
            *seen_in_handler.borrow_mut() = Some(op.clone());
            Ok(Response::mcp_result(McpResult::ok(
                json!({"preset": "Игра 🎮"}),
            )))
        });
        let input = init_lines()
            + "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"select_preset\",\"arguments\":{\"preset\":\"Игра 🎮\"}}}\n";
        let (_, lines) = serve(&input, &mut handler);
        assert_eq!(
            *seen.borrow(),
            Some(McpOp::SelectPreset {
                preset: "Игра 🎮".to_owned()
            })
        );
        assert_eq!(lines[1]["result"]["structuredContent"]["preset"], "Игра 🎮");
    }

    #[test]
    fn remote_errors_and_dropped_channels_become_structured_tool_errors() {
        let input = init_lines()
            + "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"get_status\",\"arguments\":{}}}\n";
        // App error (disabled).
        let mut disabled: Handler = Box::new(|_| {
            Ok(Response::mcp_result(McpResult::err(McpError::new(
                McpErrorCode::Disabled,
                "MCP is turned off",
            ))))
        });
        let (_, lines) = serve(&input, &mut disabled);
        assert_eq!(lines[1]["result"]["isError"], true);
        assert_eq!(
            lines[1]["result"]["structuredContent"]["error"]["code"],
            "disabled"
        );

        // Older primary: before 1.2.0 (control protocol v1 refusal), and 1.2 handed a tool of
        // 1.3.0, in the words its reader refuses the frame with.
        for refusal in [
            "CrossFX speaks control protocol v1, the caller speaks v2",
            "malformed request: unknown variant `set_speed_mode`, expected one of `get_status`, \
             `list_presets` at line 1 column 60",
        ] {
            let mut older: Handler = Box::new(move |_| Ok(Response::failed(refusal)));
            let (_, lines) = serve(&input, &mut older);
            assert_eq!(lines[1]["result"]["isError"], true);
            let message = lines[1]["result"]["structuredContent"]["error"]["message"]
                .as_str()
                .unwrap();
            assert!(message.contains("older than this bridge"), "{message}");
        }

        // No running instance.
        let mut missing: Handler =
            Box::new(|_| Err(io::Error::new(io::ErrorKind::NotFound, "no such pipe")));
        let (_, lines) = serve(&input, &mut missing);
        assert_eq!(
            lines[1]["result"]["structuredContent"]["error"]["code"],
            "not_running"
        );

        // Permission denied: channel owned by another account or low integrity.
        let mut denied: Handler = Box::new(|_| {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "access denied",
            ))
        });
        let (_, lines) = serve(&input, &mut denied);
        assert_eq!(
            lines[1]["result"]["structuredContent"]["error"]["code"],
            "refused"
        );

        // Timeout after sending: uncertain, never retried.
        let calls = std::rc::Rc::new(std::cell::Cell::new(0));
        let counter = std::rc::Rc::clone(&calls);
        let mut slow: Handler = Box::new(move |_| {
            counter.set(counter.get() + 1);
            Err(io::Error::new(io::ErrorKind::TimedOut, "slow"))
        });
        let (_, lines) = serve(&input, &mut slow);
        assert_eq!(calls.get(), 1, "a timed-out call is not sent again");
        assert_eq!(
            lines[1]["result"]["structuredContent"]["error"]["code"],
            "timeout"
        );
    }

    #[test]
    fn empty_input_ends_with_zero_and_closed_output_stops_quietly() {
        let (code, lines) = serve("", &mut ok_handler());
        assert_eq!(code, 0);
        assert!(lines.is_empty());

        struct Closed;
        impl Write for Closed {
            fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut reader =
            Cursor::new(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n".to_vec());
        let mut handler = ok_handler();
        let mut closed = Closed;
        let code = serve_io(&mut reader, &mut closed, "1.2.0", &mut handler);
        assert_eq!(code, 0);
    }

    #[test]
    fn malformed_params_and_ids_are_reported_as_invalid_requests_or_params() {
        let input = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":7}}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":{},\"method\":\"ping\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":[]}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{}}\n",
        );
        let (_, lines) = serve(input, &mut ok_handler());
        assert_eq!(lines[0]["error"]["code"], -32602);
        assert_eq!(lines[1]["error"]["code"], -32600);
        // None of the malformed requests initialized the session, so tools/call before
        // initialize reports not initialized first.
        assert_eq!(lines[2]["error"]["code"], -32002);
        assert_eq!(lines[3]["error"]["code"], -32002);
        // No request initialized the session, so a tools/call now is not initialized.
        let (_, lines) = serve(
            "{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/call\",\"params\":{\"name\":\"get_status\"}}\n",
            &mut ok_handler(),
        );
        assert_eq!(lines[0]["error"]["code"], -32002);
    }

    #[test]
    fn the_internal_error_constant_is_used_for_a_broken_remote_reply() {
        let mut bad: Handler = Box::new(|_| Ok(Response::failed("")));
        let input = init_lines()
            + "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"get_status\",\"arguments\":{}}}\n";
        let (_, lines) = serve(&input, &mut bad);
        assert_eq!(
            lines[1]["result"]["structuredContent"]["error"]["code"],
            "internal"
        );
        assert_eq!(PARSE_ERROR, -32700);
    }
}
