//! MCP server (Model Context Protocol, JSON-RPC over stdin/stdout) for pathway models.
//! Add it to an MCP client (Claude Desktop, Claude Code, …) with `pathway-cli mcp-config`.

#[path = "../headless.rs"]
mod headless;

use serde_json::{Value, json};
use std::io::{BufRead, Write};

const LATEST: &str = "2025-06-18";

fn reply(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn error(id: &Value, code: i64, msg: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": msg}})
}

/// Answer one JSON-RPC message; `None` for notifications.
pub fn handle(msg: &Value) -> Option<Value> {
    let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let id = msg.get("id")?; // no id = notification
    Some(match method {
        "initialize" => {
            let v = msg.pointer("/params/protocolVersion").and_then(|v| v.as_str()).unwrap_or(LATEST);
            reply(id, json!({
                "protocolVersion": v,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "pathway-mcp", "version": env!("CARGO_PKG_VERSION")},
                "instructions": "Tools for biological pathway models (SBML, KGML, BioPAX, GPML, COBRA JSON, Metatool): info, convert, fba, fva, knockouts, efm, path, scope, cycles, dead ends, hubs. Pass absolute file paths."
            }))
        }
        "ping" => reply(id, json!({})),
        "tools/list" => reply(id, json!({"tools": headless::TOOLS.iter().map(|t| json!({"name": t.name, "description": t.desc, "inputSchema": headless::schema(t)})).collect::<Vec<_>>()})),
        "tools/call" => {
            let name = msg.pointer("/params/name").and_then(|v| v.as_str()).unwrap_or("");
            let args = msg.pointer("/params/arguments").cloned().unwrap_or(json!({}));
            if !headless::TOOLS.iter().any(|t| t.name == name) {
                return Some(error(id, -32602, &format!("unknown tool `{name}`")));
            }
            // a panic in the analysis must not kill the server
            let res = std::panic::catch_unwind(|| headless::call(name, &args)).unwrap_or_else(|_| Err("internal error".into()));
            match res {
                Ok(v) => reply(id, json!({"content": [{"type": "text", "text": serde_json::to_string_pretty(&v).unwrap_or_default()}], "isError": false})),
                Err(e) => reply(id, json!({"content": [{"type": "text", "text": e}], "isError": true})),
            }
        }
        _ => error(id, -32601, &format!("method not found: {method}")),
    })
}

fn main() {
    if std::env::args().any(|a| a == "--version") {
        return println!("pathway-mcp {}", env!("CARGO_PKG_VERSION"));
    }
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let resp = match serde_json::from_str::<Value>(&line) {
            Ok(Value::Array(batch)) => {
                let r: Vec<Value> = batch.iter().filter_map(handle).collect();
                (!r.is_empty()).then_some(Value::Array(r))
            }
            Ok(m) => handle(&m),
            Err(e) => Some(error(&Value::Null, -32700, &format!("parse error: {e}"))),
        };
        if let Some(r) = resp {
            let _ = writeln!(out, "{r}");
            let _ = out.flush();
        }
    }
}
