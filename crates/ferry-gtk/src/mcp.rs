//! `ferry mcp`: a Model Context Protocol server on stdin/stdout (JSON-RPC 2.0, one message per line), so AI
//! assistants (Claude, Cursor, VS Code…) can list, add, pause, resume and remove downloads. It goes through the running
//! app's D-Bus interface like the command line ([`crate::cli`]); it opens no network port. Removing never deletes a
//! finished file.

use std::collections::HashMap;
use std::io::{BufRead, Write};

use gtk::glib::{self, Variant};
use gtk::prelude::*;
use serde_json::{Value, json};

use crate::cli;
use crate::config::VERSION;

/// Protocol versions this server speaks, newest first.
const VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
/// A line longer than this is not read as a message.
const MAX_LINE: usize = 1 << 20;

pub fn run() -> glib::ExitCode {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    let mut input = stdin.lock();
    let mut line = Vec::new();
    loop {
        line.clear();
        // A message of up to MAX_LINE bytes, plus its newline.
        match std::io::Read::take(&mut input, MAX_LINE as u64 + 1).read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) if !line.ends_with(b"\n") && line.len() > MAX_LINE => {
                // The rest of an over-long line is skipped up to its end, and only that.
                let mut skip = Vec::new();
                let _ = input.read_until(b'\n', &mut skip);
                let reply = error(Value::Null, -32700, "message too large");
                if send(&mut stdout, &reply).is_err() {
                    break;
                }
                continue;
            }
            Ok(_) => {}
        }
        // Not UTF-8: a parse error for the client, not the end of the server.
        let Ok(text) = std::str::from_utf8(&line) else {
            if send(&mut stdout, &error(Value::Null, -32700, "parse error")).is_err() {
                break;
            }
            continue;
        };
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(text) {
            Ok(message) => handle(&message),
            Err(_) => Some(error(Value::Null, -32700, "parse error")),
        };
        if let Some(reply) = reply
            && send(&mut stdout, &reply).is_err()
        {
            break;
        }
    }
    glib::ExitCode::SUCCESS
}

fn send(out: &mut impl Write, value: &Value) -> std::io::Result<()> {
    writeln!(out, "{value}")?;
    out.flush()
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn result(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// The answer to one message; None for notifications.
fn handle(message: &Value) -> Option<Value> {
    let id = message.get("id").cloned();
    let method = message.get("method").and_then(Value::as_str).unwrap_or_default();
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    // A message without an id is a notification ("notifications/initialized", …): no answer.
    let id = id?;
    Some(match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or_default();
            let version = VERSIONS.iter().find(|v| **v == asked).copied().unwrap_or(VERSIONS[0]);
            result(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "ferry", "title": "Ferry download manager", "version": VERSION },
                    "instructions": "Ferry is the user's download manager. Downloads are numbered; use list_downloads to see them.",
                }),
            )
        }
        "ping" => result(id, json!({})),
        "tools/list" => result(id, json!({ "tools": tools() })),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or_default();
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            match call_tool(name, &args) {
                Ok(text) => result(id, json!({ "content": [{ "type": "text", "text": text }] })),
                Err(ToolError::Unknown) => error(id, -32602, &format!("unknown tool: {name}")),
                // A tool that ran and failed: the assistant reads why.
                Err(ToolError::Failed(text)) => {
                    result(id, json!({ "content": [{ "type": "text", "text": text }], "isError": true }))
                }
            }
        }
        _ => error(id, -32601, &format!("method not found: {method}")),
    })
}

fn tools() -> Value {
    let id_only = json!({
        "type": "object",
        "properties": { "id": { "type": "integer", "description": "The download's number from list_downloads" } },
        "required": ["id"],
    });
    json!([
        {
            "name": "list_downloads",
            "description": "List the downloads in Ferry with their number, state (queued, downloading, paused, finished, failed, cancelled), progress, file path and any error.",
            "inputSchema": { "type": "object", "properties": {} },
            "annotations": { "readOnlyHint": true },
        },
        {
            "name": "add_download",
            "description": "Add a download to Ferry (http, https, ftp or ftps link). Starts Ferry if it is not running. Returns the download's number.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "The link to the file" },
                    "folder": { "type": "string", "description": "Absolute path of the folder to save it in; the user's download folder if left out. Outside the download folder the user has to confirm in Ferry's window." },
                    "filename": { "type": "string", "description": "The file name to save it under" },
                    "checksum": { "type": "string", "description": "SHA-256 or SHA-512 the finished file must match" },
                    "paused": { "type": "boolean", "description": "Add it paused instead of starting it" },
                },
                "required": ["url"],
            },
        },
        { "name": "pause_download", "description": "Pause a download.", "inputSchema": id_only },
        { "name": "resume_download", "description": "Resume a paused or failed download.", "inputSchema": id_only },
        {
            "name": "remove_download",
            "description": "Remove a download from Ferry's list. An unfinished one is cancelled and its partial data deleted; a finished file is never deleted.",
            "inputSchema": id_only,
            "annotations": { "destructiveHint": true },
        },
    ])
}

enum ToolError {
    Unknown,
    Failed(String),
}

impl From<String> for ToolError {
    fn from(text: String) -> Self {
        ToolError::Failed(text)
    }
}

fn call_tool(name: &str, args: &Value) -> Result<String, ToolError> {
    let text = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    match name {
        "list_downloads" => {
            let list: Vec<Value> = cli::downloads()?
                .into_iter()
                .map(|(id, name, url, state, path, size, done, speed, error)| {
                    json!({
                        "id": id, "name": name, "url": url, "state": state, "path": path,
                        "size": (size > 0).then_some(size), "downloaded": done,
                        "bytes_per_second": speed, "error": (!error.is_empty()).then_some(error),
                    })
                })
                .collect();
            Ok(serde_json::to_string_pretty(&list).unwrap_or_default())
        }
        "add_download" => {
            let url = text("url").ok_or_else(|| "url is required".to_string())?;
            let mut options: HashMap<String, Variant> = HashMap::new();
            if let Some(folder) = text("folder") {
                if !std::path::Path::new(folder).is_absolute() {
                    return Err("folder must be an absolute path".to_string().into());
                }
                options.insert("folder".into(), folder.to_variant());
            }
            if let Some(name) = text("filename") {
                options.insert("filename".into(), name.to_variant());
            }
            if let Some(sum) = text("checksum") {
                options.insert("checksum".into(), sum.to_variant());
            }
            if args.get("paused").and_then(Value::as_bool) == Some(true) {
                options.insert("paused".into(), true.to_variant());
            }
            let reply = cli::call("Add", Some(&(url, options).to_variant()), true)?;
            let (id,) = reply.get::<(u64,)>().ok_or_else(|| "unexpected answer".to_string())?;
            Ok(if id == 0 {
                "The folder is outside the user's download folder, so Ferry asks the user to confirm this download in its window.".to_string()
            } else {
                format!("Added as download {id}.")
            })
        }
        "pause_download" | "resume_download" | "remove_download" => {
            let id = args.get("id").and_then(Value::as_u64).ok_or_else(|| "id is required".to_string())?;
            let method = match name {
                "pause_download" => "Pause",
                "resume_download" => "Resume",
                _ => "Remove",
            };
            cli::call(method, Some(&(id,).to_variant()), false)?;
            Ok(match name {
                "pause_download" => format!("Download {id} paused."),
                "resume_download" => format!("Download {id} resumed."),
                _ => format!("Download {id} removed from the list."),
            })
        }
        _ => Err(ToolError::Unknown),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_the_handshake_and_lists_tools() {
        let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}});
        let reply = handle(&init).unwrap();
        assert_eq!(reply["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(reply["result"]["serverInfo"]["name"], "ferry");
        // An unknown version gets the newest.
        let reply =
            handle(&json!({"jsonrpc": "2.0", "id": 2, "method": "initialize", "params": {"protocolVersion": "1999"}}));
        assert_eq!(reply.unwrap()["result"]["protocolVersion"], VERSIONS[0]);
        assert!(handle(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).is_none());
        let tools = handle(&json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"})).unwrap();
        let names: Vec<&str> =
            tools["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["list_downloads", "add_download", "pause_download", "resume_download", "remove_download"]);
        let unknown = handle(&json!({"jsonrpc": "2.0", "id": 4, "method": "resources/list"})).unwrap();
        assert_eq!(unknown["error"]["code"], -32601);
    }

    #[test]
    fn checks_tool_arguments_before_calling_ferry() {
        let call =
            |args: Value| handle(&json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": args})).unwrap();
        let reply = call(json!({"name": "add_download", "arguments": {}}));
        assert_eq!(reply["result"]["isError"], true);
        let reply = call(
            json!({"name": "add_download", "arguments": {"url": "https://a.example/x", "folder": "relative/dir"}}),
        );
        assert_eq!(reply["result"]["isError"], true);
        let reply = call(json!({"name": "pause_download", "arguments": {"id": "seven"}}));
        assert_eq!(reply["result"]["isError"], true);
        let reply = call(json!({"name": "format_disk", "arguments": {}}));
        assert_eq!(reply["error"]["code"], -32602);
    }
}
