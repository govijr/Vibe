use std::{io, time::Duration};

use serde_json::{Value, json};

use crate::automation::protocol;

use super::Result;

pub(super) fn run(command: &str, mut args: impl Iterator<Item = String>) -> Result<()> {
    let token = std::env::var("VIBE_HOST_TOKEN").ok();
    let port = std::env::var("VIBE_HOST_PORT")
        .unwrap_or_else(|_| "47821".into())
        .parse::<u16>()
        .map_err(|_| "VIBE_HOST_PORT must be a valid port.")?;
    let endpoint = match std::env::var("VIBE_HOST_URL") {
        Ok(origin) => {
            if token.is_none() {
                return Err("Set VIBE_HOST_TOKEN for a remote host.".into());
            }
            let mut url = url::Url::parse(&origin).map_err(|e| e.to_string())?;
            if url.scheme() != "https"
                || !url.username().is_empty()
                || url.password().is_some()
                || url.path() != "/"
                || url.query().is_some()
                || url.fragment().is_some()
            {
                return Err("VIBE_HOST_URL must be an HTTPS origin.".into());
            }
            url.set_path("/v1/call");
            url.to_string()
        }
        Err(_) => format!("http://127.0.0.1:{port}/v1/call"),
    };
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .new_agent();
    let call = |method: &str, mut params: Value| {
        let object = params
            .as_object_mut()
            .ok_or("Pass arguments as an object.")?;
        object.insert("method".into(), json!(method));
        object
            .entry("request_id")
            .or_insert_with(|| json!(super::identifier()));
        let Some(token) = &token else {
            return super::ipc::call(params);
        };
        let mut response = agent
            .post(&endpoint)
            .header("Authorization", format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .send(params.to_string())
            .map_err(|e| e.to_string())?;
        let body = response
            .body_mut()
            .read_to_string()
            .map_err(|e| e.to_string())?;
        let value: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
        if let Some(error) = value["error"].as_str() {
            return Err(error.to_owned());
        }
        value
            .get("result")
            .cloned()
            .ok_or("Invalid host reply.".into())
    };
    if command == "mcp" {
        if args.next().is_some() {
            return Err("Usage: gx host mcp".into());
        }
        let tools = [json!({
            "name": "vibe_host_call",
            "description": "Call Vibe Host. List projects first, then pass a project ID to project operations.",
            "inputSchema": {
                "type": "object", "properties": {
                    "method": {"type": "string", "enum": ["projects.list", "agents.list", "files.list",
                        "chats.list", "chat.get", "chat.start", "chat.send", "chat.stop", "chat.approve", "chat.reopen", "desktop.status",
                        "jobs.list", "job.get", "job.start", "job.stop", "previews.list"]},
                    "params": {"type": "object"}
                }, "required": ["method"], "additionalProperties": false
            }
        })];
        let mut input = io::stdin().lock();
        let mut output = io::stdout().lock();
        while let Some(line) = protocol::read_line(&mut input).map_err(|e| e.to_string())? {
            if let Some(reply) = protocol::mcp_reply(
                &line,
                &tools,
                "vibe-host",
                "Use project IDs from projects.list to target project operations.",
                |_, params| {
                    call(
                        super::field(&params, "method")?,
                        params.get("params").cloned().unwrap_or(json!({})),
                    )
                },
            ) {
                protocol::write_line(&mut output, &reply).map_err(|e| e.to_string())?;
            }
        }
        return Ok(());
    }
    let method = args.next().ok_or("Usage: gx host call METHOD [JSON]")?;
    let params = args
        .next()
        .map(|text| serde_json::from_str(&text))
        .transpose()
        .map_err(|e| e.to_string())?
        .unwrap_or(json!({}));
    if args.next().is_some() {
        return Err("Pass arguments as a single JSON object.".into());
    }
    let result = call(&method, params)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&result).map_err(|e| e.to_string())?
    );
    Ok(())
}
