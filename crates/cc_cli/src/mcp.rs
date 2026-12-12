//! A Model Context Protocol server over standard input/output: JSON-RPC 2.0
//! messages, one per line. Every engine command is an MCP tool with the
//! same name, description and input schema.
//!
//! When the ConstructCraft app is running (and the server was not started on
//! a project of its own), the tools run in the app's open project over the
//! live link ([`cc_engine::live`]), so the user sees each change in the
//! window; otherwise one session of its own lives as long as the server. The
//! link is looked for until the server's own session has been edited, and
//! looked for again after the app closes.

use cc_engine::live::Client;
use cc_engine::{CommandKind, Session};
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::path::PathBuf;

/// Protocol revisions this server speaks, newest first.
const VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "ConstructCraft BIM engine. When the ConstructCraft app is open the tools work on the \
project open in its window, and the user sees each change as it is made (app_context says whether it is, \
what view is active and what the user has selected); otherwise one project is open per session: start with \
project_new, project_open or ifc_import; save with project_save. Lengths are meters, angles degrees, \
points [x, y]. Levels, types, views and materials accept an id or a name; elements take ids (see \
elements_list). element_get/type_get/view_get show the params that element_set/type_set/view_set change. \
Every edit is one undo step (undo, redo).";

/// The tool that tells about the app (not an engine command).
const CONTEXT_TOOL: &str = "app_context";

/// Longest message line read, in bytes; a longer one is skipped and answered
/// with a parse error.
pub const MAX_LINE: usize = 64 * 1024 * 1024;

/// One line of input.
enum Line {
    Text(String),
    /// Longer than [`MAX_LINE`] (the rest of it was read and dropped).
    TooLong,
    /// Not UTF-8.
    NotUtf8,
}

/// Read the next line (without its end), keeping at most `max` bytes of it;
/// `None` at the end of the input.
fn read_line(input: &mut impl BufRead, max: usize) -> std::io::Result<Option<Line>> {
    let mut bytes = Vec::new();
    let mut too_long = false;
    let mut any = false;
    loop {
        let buf = input.fill_buf()?;
        if buf.is_empty() {
            break;
        }
        any = true;
        let (chunk, done) = match buf.iter().position(|&b| b == b'\n') {
            Some(i) => (&buf[..i], Some(i + 1)),
            None => (buf, None),
        };
        if !too_long {
            if bytes.len() + chunk.len() > max {
                too_long = true;
                bytes = Vec::new();
            } else {
                bytes.extend_from_slice(chunk);
            }
        }
        let used = done.unwrap_or(buf.len());
        input.consume(used);
        if done.is_some() {
            break;
        }
    }
    if !any {
        return Ok(None);
    }
    if too_long {
        return Ok(Some(Line::TooLong));
    }
    if bytes.last() == Some(&b'\r') {
        bytes.pop();
    }
    Ok(Some(String::from_utf8(bytes).map_or(Line::NotUtf8, Line::Text)))
}

/// Where the tools run.
enum Link {
    /// The server's own session only (a project or plugins were given, or
    /// `--no-app`).
    Off,
    /// The own session, looking for the app in this folder before each
    /// request until the session is edited.
    Seeking(PathBuf),
    /// The app's session.
    Live(Box<Client>, PathBuf),
    /// The app was reached and then closed: looked for again, and meanwhile
    /// tools fail rather than edit another project.
    Lost(PathBuf),
}

/// The server's state: its own session and the link to the app.
pub struct Mcp {
    session: Session,
    link: Link,
    /// The own session was edited: the tools stay on it.
    used: bool,
}

impl Mcp {
    /// Serve `session` only.
    pub fn local(session: Session) -> Self {
        Self { session, link: Link::Off, used: false }
    }

    /// Serve the app whose discovery file is in `dir` while it runs, and
    /// `session` until it is reached.
    pub fn linked(session: Session, dir: PathBuf) -> Self {
        Self { session, link: Link::Seeking(dir), used: false }
    }

    /// Reach the app when the link allows it: whether the tools moved
    /// (between the own session and the app's).
    fn reach(&mut self) -> bool {
        let dir = match &self.link {
            Link::Seeking(dir) if !self.used => dir.clone(),
            Link::Lost(dir) => dir.clone(),
            _ => return false,
        };
        let Some(client) = Client::connect(&dir) else { return false };
        eprintln!(
            "ccad mcp: connected to the ConstructCraft app (process {}, version {})",
            client.discovery.pid, client.discovery.version
        );
        self.link = Link::Live(Box::new(client), dir);
        true
    }

    /// Ask the app; a broken connection loses the link.
    fn ask(&mut self, method: &str, params: Value) -> Option<Result<Value, Value>> {
        let Link::Live(client, dir) = &mut self.link else { return None };
        match client.call(method, params) {
            Ok(answer) => Some(answer),
            Err(e) => {
                eprintln!("ccad mcp: lost the link to the ConstructCraft app: {e}");
                self.link = Link::Lost(dir.clone());
                Some(Err(lost()))
            }
        }
    }
}

fn lost() -> Value {
    json!({
        "code": "io",
        "message": "the ConstructCraft app was closed: nothing was run. Ask the user to open it again \
                    (with the project) and retry.",
    })
}

/// Serve until standard input closes.
pub fn serve(mcp: Mcp, input: impl BufRead, output: impl Write) -> std::io::Result<()> {
    serve_with(mcp, input, output, MAX_LINE)
}

fn serve_with(mut mcp: Mcp, mut input: impl BufRead, mut output: impl Write, max: usize) -> std::io::Result<()> {
    let mut initialized = false;
    while let Some(line) = read_line(&mut input, max)? {
        let line = match line {
            Line::Text(line) => line,
            Line::TooLong => {
                writeln!(
                    output,
                    "{}",
                    error(Value::Null, -32700, &format!("parse error: a message over {max} bytes"))
                )?;
                output.flush()?;
                continue;
            }
            Line::NotUtf8 => {
                writeln!(output, "{}", error(Value::Null, -32700, "parse error: the message is not UTF-8"))?;
                output.flush()?;
                continue;
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        let parsed = serde_json::from_str::<Value>(&line);
        // The tools move to the app (or back) before the request is answered.
        let moved = parsed.is_ok() && mcp.reach();
        if moved && initialized {
            writeln!(output, "{}", json!({ "jsonrpc": "2.0", "method": "notifications/tools/list_changed" }))?;
        }
        let replies = match parsed {
            Ok(Value::Array(batch)) => batch.into_iter().filter_map(|m| handle(&mut mcp, m)).collect(),
            Ok(message) => handle(&mut mcp, message).into_iter().collect(),
            Err(e) => vec![error(Value::Null, -32700, &format!("parse error: {e}"))],
        };
        initialized = true;
        for reply in replies {
            writeln!(output, "{reply}")?;
        }
        output.flush()?;
    }
    Ok(())
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn reply(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// The reply to one message (none for notifications).
pub fn handle(mcp: &mut Mcp, message: Value) -> Option<Value> {
    let id = message.get("id").cloned();
    let method = message.get("method").and_then(Value::as_str).unwrap_or_default();
    let params = message.get("params").cloned().unwrap_or(json!({}));
    // Notifications (no id) get no reply; responses to our requests do not occur.
    let id = id?;
    Some(match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or_default();
            let version = VERSIONS.iter().find(|v| **v == asked).copied().unwrap_or(VERSIONS[0]);
            reply(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": { "listChanged": true } },
                    "serverInfo": { "name": "constructcad", "title": "ConstructCraft", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": INSTRUCTIONS,
                }),
            )
        }
        "ping" => reply(id, json!({})),
        "tools/list" => match commands(mcp) {
            Ok(list) => reply(id, json!({ "tools": tools(&list) })),
            Err(e) => error(id, -32603, e["message"].as_str().unwrap_or("the app did not list its commands")),
        },
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return Some(error(id, -32602, "tools/call needs a name"));
            };
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            if name == CONTEXT_TOOL {
                return Some(reply(id, result(context(mcp))));
            }
            if let Link::Lost(_) = mcp.link {
                return Some(reply(id, result(Err(lost()))));
            }
            if let Some(answer) = mcp.ask("execute", json!({ "name": name, "args": args })) {
                // The app answers unknown names as an engine error.
                if answer.as_ref().err().and_then(|e| e["code"].as_str()) == Some("unknown_command") {
                    return Some(error(id, -32602, &format!("unknown tool: {name}")));
                }
                return Some(reply(id, result(answer)));
            }
            let Some(kind) = mcp.session.kind_of(name) else {
                return Some(error(id, -32602, &format!("unknown tool: {name}")));
            };
            let answer = call(&mut mcp.session, name, args);
            if kind != CommandKind::Query && answer.is_ok() {
                mcp.used = true;
            }
            reply(id, result(answer))
        }
        _ => error(id, -32601, &format!("method not found: {method}")),
    })
}

/// The catalog where the tools run, as the engine lists it.
fn commands(mcp: &mut Mcp) -> Result<Vec<Value>, Value> {
    if let Some(answer) = mcp.ask("commands", json!({})) {
        return answer.map(|list| list.as_array().cloned().unwrap_or_default());
    }
    Ok(mcp.session.commands().iter().filter_map(|c| serde_json::to_value(c).ok()).collect())
}

/// What `app_context` answers.
fn context(mcp: &mut Mcp) -> Result<Value, Value> {
    if let Some(answer) = mcp.ask("context", json!({})) {
        return answer.map(|mut c| {
            if let Some(object) = c.as_object_mut() {
                object.insert("connected".into(), json!(true));
            }
            c
        });
    }
    let why = match mcp.link {
        Link::Off => "this server was started on a project of its own (-p, --plugins or --no-app)",
        Link::Lost(_) => "the app was closed; open it again to reconnect",
        _ if mcp.used => "this server already edited a project of its own; restart it to work in the app",
        _ => "the ConstructCraft app is not running, or its live link is off in Preferences",
    };
    Ok(json!({
        "connected": false,
        "message": format!("Not connected to the ConstructCraft app: {why}. The tools work on a project of this server's own."),
    }))
}

fn tools(commands: &[Value]) -> Vec<Value> {
    let mut list: Vec<Value> = commands
        .iter()
        .map(|c| {
            let kind = c["kind"].as_str().unwrap_or("edit");
            let name = c["name"].as_str().unwrap_or_default();
            let query = kind == "query";
            // Commands that work with files reach beyond the open project.
            let files = kind == "file" || c["reads_files"].as_bool().unwrap_or(false);
            json!({
                "name": name,
                "description": c["description"],
                "inputSchema": c["input_schema"],
                "annotations": {
                    "readOnlyHint": query && !files,
                    "destructiveHint": !query && (name.contains("delete") || kind == "file"),
                    "idempotentHint": query && !files,
                    "openWorldHint": files,
                },
            })
        })
        .collect();
    list.push(json!({
        "name": CONTEXT_TOOL,
        "description": "Whether the tools work on the project open in the ConstructCraft app, and what the user \
                        sees there: the project's file and name, unsaved changes, the active view, the active \
                        level, the selected elements (ids and categories) and the last steps of the undo history.",
        "inputSchema": { "type": "object", "properties": {} },
        "annotations": { "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
    }));
    list
}

/// Run a command in the own session; plugins' prints go to standard error
/// (standard output carries the protocol).
fn call(session: &mut Session, name: &str, args: Value) -> Result<Value, Value> {
    let result = session.execute(name, args);
    for line in session.take_extension_messages() {
        eprintln!("{line}");
    }
    result.map_err(|e| serde_json::to_value(e).unwrap_or_else(|_| json!({ "message": "error" })))
}

/// A tool result: the command's JSON as text and as structured content;
/// failures are tool errors the model can read and correct.
fn result(answer: Result<Value, Value>) -> Value {
    match answer {
        Ok(out) => {
            let text = serde_json::to_string_pretty(&out).unwrap_or_default();
            // Structured content must be an object.
            let structured = if out.is_object() { out } else { json!({ "result": out }) };
            json!({ "content": [{ "type": "text", "text": text }], "structuredContent": structured, "isError": false })
        }
        Err(e) => {
            let text = serde_json::to_string_pretty(&json!({ "error": e })).unwrap_or_default();
            json!({ "content": [{ "type": "text", "text": text }], "isError": true })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_and_non_utf8_lines_get_parse_errors() {
        let mut input = b"\xff\xfe{}\n".to_vec();
        input.extend_from_slice(&[b'x'; 100]);
        input.push(b'\n');
        input.extend_from_slice(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\r\n");
        let mut out = Vec::new();
        serve_with(Mcp::local(Session::default()), &input[..], &mut out, 50).unwrap();
        let replies: Vec<Value> =
            String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(replies.len(), 3, "{replies:?}");
        assert_eq!(replies[0]["error"]["code"], -32700);
        assert_eq!(replies[1]["error"]["code"], -32700);
        assert_eq!(replies[2]["id"], 1);
        assert!(replies[2]["result"].is_object());
    }
}
