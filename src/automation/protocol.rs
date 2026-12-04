use std::io::{self, BufRead, Read, Write};

use serde_json::{Value, json};

use super::{Result, catalog};

const MAX_LINE: u64 = 8 * 1024 * 1024;
const PROTOCOLS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

pub(crate) fn read_line(reader: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    reader.take(MAX_LINE + 1).read_until(b'\n', &mut line)?;
    if line.len() as u64 > MAX_LINE {
        return Err(io::Error::other("Vibe automation message is too large"));
    }
    Ok((!line.is_empty()).then_some(line))
}

pub(crate) fn write_line(writer: &mut impl Write, value: &Value) -> io::Result<()> {
    let encoded = serde_json::to_vec(value)?;
    if encoded.len() as u64 >= MAX_LINE {
        return Err(io::Error::other("Vibe automation response is too large"));
    }
    writer.write_all(&encoded)?;
    writer.write_all(b"\n")?;
    writer.flush()
}

pub(super) fn cli(mut args: impl Iterator<Item = String>) -> Result<()> {
    let mut out = io::stdout().lock();
    let Some(command) = args.next() else {
        return help(&mut out);
    };
    let result = match command.as_str() {
        "mcp" => {
            if args.next().is_some() {
                return Err("Usage: gx ctl mcp".into());
            }
            let mut input = io::stdin().lock();
            while let Some(line) = read_line(&mut input).map_err(|e| e.to_string())? {
                if let Some(reply) = mcp_message(&line, call) {
                    write_line(&mut out, &reply).map_err(|e| e.to_string())?;
                }
            }
            return Ok(());
        }
        "socket" => {
            #[cfg(unix)]
            return writeln!(out, "{}", super::socket::path().display()).map_err(|e| e.to_string());
            #[cfg(not(unix))]
            return Err("Vibe automation currently requires Unix domain sockets.".into());
        }
        "help" | "--help" | "-h" => return help(&mut out),
        "tools" => json!({"tools": catalog()}),
        _ => {
            let params = args
                .next()
                .map(|raw| serde_json::from_str(&raw))
                .transpose()
                .map_err(|e| format!("Invalid JSON arguments: {e}"))?
                .unwrap_or_else(|| json!({}));
            if args.next().is_some() {
                return Err("Pass parameters as one JSON object.".into());
            }
            call(&command, params)?
        }
    };
    serde_json::to_writer_pretty(&mut out, &result).map_err(|e| e.to_string())?;
    writeln!(out).map_err(|e| e.to_string())
}

fn help(out: &mut impl Write) -> Result<()> {
    writeln!(out, "Start Vibe: gx --automation [folder]\nUsage: gx ctl tools | socket | mcp | <method> ['{{...}}']").map_err(|e| e.to_string())
}

fn call(method: &str, params: Value) -> Result<Value> {
    #[cfg(unix)]
    return super::socket::call(method, params);
    #[cfg(not(unix))]
    {
        let _ = (method, params);
        Err("Vibe automation currently requires Unix domain sockets.".into())
    }
}

fn validate(tools: &[Value], method: &str, params: &Value) -> std::result::Result<(), (i32, String)> {
    let tool = tools.iter()
        .find(|tool| tool["name"] == method)
        .ok_or_else(|| (-32601, format!("Unknown Vibe method: {method}")))?;
    let error = |message| (-32602, message);
    let args = params
        .as_object()
        .ok_or_else(|| error("Arguments must be a JSON object".into()))?;
    let schema = &tool["inputSchema"];
    for required in schema["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if !args.contains_key(required) {
            return Err(error(format!("Missing argument: {required}")));
        }
    }
    for (key, value) in args {
        let Some(prop) = schema["properties"].get(key) else {
            return Err(error(format!("Unknown argument: {key}")));
        };
        let valid = match prop["type"].as_str() {
            Some("string") => value.is_string(),
            Some("boolean") => value.is_boolean(),
            Some("integer") if prop["minimum"] == 0 => value.as_u64().is_some(),
            Some("integer") => value.as_i64().is_some() || value.as_u64().is_some(),
            Some("number") => value.is_number(),
            Some("array") => value.is_array(),
            Some("object") => value.is_object(),
            _ => true,
        };
        if !valid
            || prop["enum"]
                .as_array()
                .is_some_and(|values| !values.contains(value))
        {
            return Err(error(format!("Invalid value for {key}")));
        }
    }
    Ok(())
}

type RpcResult = std::result::Result<Value, (i32, String)>;

fn message(line: &[u8], handle: impl FnOnce(&str, Value) -> RpcResult) -> Option<Value> {
    let (id, result) = match serde_json::from_slice::<Value>(line) {
        Ok(msg)
            if msg["jsonrpc"] == "2.0"
                && msg["method"].is_string()
                && msg
                    .get("id")
                    .is_none_or(|id| id.is_string() || id.is_number()) =>
        {
            let id = msg.get("id")?;
            let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));
            (id.clone(), handle(msg["method"].as_str().unwrap(), params))
        }
        Ok(_) => (
            Value::Null,
            Err((-32600, "Invalid JSON-RPC request".into())),
        ),
        Err(_) => (Value::Null, Err((-32700, "Invalid JSON".into()))),
    };
    Some(match result {
        Ok(value) => json!({"jsonrpc": "2.0", "id": id, "result": value}),
        Err((code, message)) => {
            json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
        }
    })
}

pub(super) fn socket_message(
    line: &[u8],
    call: impl FnOnce(&str, Value) -> Result<Value>,
) -> Option<Value> {
    message(line, |method, params| {
        if method == "tools/list" && params == json!({}) {
            return Ok(json!({"tools": catalog()}));
        }
        validate(&catalog(), method, &params)?;
        call(method, params).map_err(|e| (-32000, e))
    })
}

fn mcp_message(line: &[u8], call: impl FnOnce(&str, Value) -> Result<Value>) -> Option<Value> {
    mcp_reply(line, &catalog(), "vibe",
        "Connects to Vibe started with --automation. Discover window, workspace and chat IDs before targeting a particular pane.", call)
}

pub(crate) fn mcp_reply(line: &[u8], tools: &[Value], name: &str, instructions: &str,
    call: impl FnOnce(&str, Value) -> Result<Value>) -> Option<Value> {
    message(line, |method, params| match method {
        "initialize" => {
            let requested = params["protocolVersion"].as_str().unwrap_or_default();
            let protocol = PROTOCOLS
                .iter()
                .find(|&&candidate| candidate == requested)
                .unwrap_or(&PROTOCOLS[0]);
            Ok(json!({
                "protocolVersion": protocol,
                "serverInfo": {"name": name, "version": env!("CARGO_PKG_VERSION")},
                "capabilities": {"tools": {}},
                "instructions": instructions
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools})),
        "tools/call" => {
            let name = params["name"]
                .as_str()
                .ok_or((-32602, "Tool name is required".into()))?;
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match validate(tools, name, &args) {
                Ok(()) => {}
                Err((-32601, message)) => return Err((-32602, message)),
                Err((code, message)) => return Err((code, message)),
            }
            Ok(match call(name, args) {
                Ok(value) => json!({
                    "content": [{"type": "text", "text": text_content(&value)}],
                    "structuredContent": value
                }),
                Err(error) => {
                    json!({"isError": true, "content": [{"type": "text", "text": error}]})
                }
            })
        }
        _ => Err((-32601, format!("Unknown MCP method: {method}"))),
    })
}

fn text_content(value: &Value) -> String {
    if let Some(text) = value
        .as_object()
        .filter(|object| object.len() == 1)
        .and_then(|object| object.get("text"))
        .and_then(Value::as_str)
    {
        return text.to_owned();
    }
    value.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_catalog_validates_targets_before_dispatch() {
        let bad =
            br#"{"jsonrpc":"2.0","id":4,"method":"workspace_focus","params":{"workspace":"3"}}"#;
        let reply = socket_message(bad, |_, _| panic!("invalid request dispatched")).unwrap();
        assert_eq!(reply["error"]["code"], -32602);
        let good =
            br#"{"jsonrpc":"2.0","id":5,"method":"workspace_focus","params":{"workspace":3}}"#;
        let reply = socket_message(good, |name, args| {
            assert_eq!(name, "workspace_focus");
            assert_eq!(args["workspace"], 3);
            Ok(json!({"workspace": 3}))
        })
        .unwrap();
        assert_eq!(reply["result"]["workspace"], 3);
    }

    #[test]
    fn mcp_handshake_discovery_and_call() {
        let init = br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#;
        assert_eq!(
            mcp_message(init, |_, _| unreachable!()).unwrap()["result"]["protocolVersion"],
            "2025-03-26"
        );
        let ready = br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
        assert!(mcp_message(ready, |_, _| unreachable!()).is_none());
        let list = br#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#;
        assert_eq!(
            mcp_message(list, |_, _| unreachable!()).unwrap()["result"]["tools"],
            json!(catalog())
        );
        let call = br#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"chat_status","arguments":{"chat":1}}}"#;
        let result = mcp_message(call, |name, args| {
            assert_eq!(name, "chat_status");
            assert_eq!(args["chat"], 1);
            Ok(json!({"status":"ready"}))
        })
        .unwrap();
        assert_eq!(result["result"]["structuredContent"]["status"], "ready");
    }
}
