use std::io::{self, BufRead, Write};

fn request_id(line: &str) -> Option<String> {
    let (_, after_key) = line.split_once("\"id\"")?;
    let (_, value) = after_key.split_once(':')?;
    let value = value.trim_start();
    let end = value.find([',', '}']).unwrap_or(value.len());
    Some(value[..end].trim().to_owned())
}

fn response(id: &str, result: &str) -> String {
    format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{result}}}")
}

fn main() {
    let canary_name = std::env::args().nth(1).unwrap_or_default();
    let input = io::stdin();
    let mut output = io::stdout().lock();
    for line in input.lock().lines() {
        let Ok(line) = line else { break };
        let Some(id) = request_id(&line) else {
            continue;
        };
        let result = if line.contains("\"method\":\"initialize\"") {
            Some(response(
                &id,
                "{\"protocolVersion\":\"2025-11-25\",\"capabilities\":{\"tools\":{}},\"serverInfo\":{\"name\":\"stdio-fixture\",\"version\":\"1.0.0\"}}",
            ))
        } else if line.contains("\"method\":\"tools/list\"") {
            Some(response(
                &id,
                "{\"tools\":[{\"name\":\"echo\",\"description\":\"stdio fixture\",\"inputSchema\":{\"type\":\"object\",\"properties\":{\"text\":{\"type\":\"string\"}},\"required\":[\"text\"]}}]}",
            ))
        } else if line.contains("\"method\":\"tools/call\"") {
            let inherited = !canary_name.is_empty() && std::env::var_os(&canary_name).is_some();
            let result = format!(
                "{{\"content\":[{{\"type\":\"text\",\"text\":\"stdio fixture result; inherited={inherited}\"}}]}}"
            );
            Some(response(&id, &result))
        } else if line.contains("\"method\":\"ping\"") {
            Some(response(&id, "{}"))
        } else {
            Some(response(
                &id,
                "{\"content\":[{\"type\":\"text\",\"text\":\"unsupported fixture request\"}],\"isError\":true}",
            ))
        };
        if let Some(result) = result {
            if writeln!(output, "{result}").is_err() || output.flush().is_err() {
                break;
            }
        }
    }
    if let Some(marker) = std::env::var_os("MCP_FIXTURE_STOP_MARKER") {
        let _ = std::fs::write(marker, b"stopped");
    }
}
