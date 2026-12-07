//! Bounded HTTP framing for the coordinator's scripted loopback providers.
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub(super) async fn request(socket: &mut TcpStream) -> anyhow::Result<(String, Vec<u8>)> {
    const LIMIT: usize = 1024 * 1024;
    let mut bytes = Vec::new();
    let mut chunk = [0_u8; 4096];
    let end = loop {
        let n = socket.read(&mut chunk).await?;
        anyhow::ensure!(n > 0, "Fixture request ended before its headers.");
        bytes.extend_from_slice(&chunk[..n]);
        anyhow::ensure!(bytes.len() <= LIMIT, "Fixture request exceeded its bound.");
        if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
            break end + 4;
        }
    };
    let headers = std::str::from_utf8(&bytes[..end])?.to_owned();
    let length = headers
        .lines()
        .find_map(|line| {
            line.split_once(':')
                .filter(|(key, _)| key.eq_ignore_ascii_case("content-length"))
                .map(|(_, value)| value.trim().parse::<usize>())
        })
        .transpose()?
        .unwrap_or(0);
    anyhow::ensure!(length <= LIMIT - end, "Fixture body exceeded its bound.");
    while bytes.len() < end + length {
        let n = socket.read(&mut chunk).await?;
        anyhow::ensure!(n > 0, "Fixture request ended before its body.");
        bytes.extend_from_slice(&chunk[..n]);
        anyhow::ensure!(bytes.len() <= LIMIT, "Fixture request exceeded its bound.");
    }
    Ok((headers, bytes[end..end + length].to_vec()))
}

pub(super) async fn response(
    socket: &mut TcpStream,
    status: &str,
    kind: &str,
    extra: &str,
    body: &str,
) -> anyhow::Result<()> {
    let response = format!("HTTP/1.1 {status}\r\ncontent-type: {kind}\r\ncontent-length: {}\r\n{extra}connection: close\r\n\r\n{body}", body.len());
    socket.write_all(response.as_bytes()).await?;
    socket.shutdown().await?;
    Ok(())
}

pub(super) fn text(text: &str) -> String {
    format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        json!({"choices":[{"index":0,"delta":{"content":text},"finish_reason":null}]}),
        json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]})
    )
}

pub(super) fn tool(call: &str, name: &str, arguments: Value, thinking: &str, text: &str) -> String {
    let arguments = arguments.to_string();
    let split = arguments.find(':').unwrap_or(0) + 1;
    let mut body = String::new();
    for delta in [
        json!({"reasoning_content":thinking}),
        json!({"content":text}),
        json!({"tool_calls":[{"index":0,"id":call,"type":"function","function":{"name":name,"arguments":&arguments[..split]}}]}),
        json!({"tool_calls":[{"index":0,"function":{"arguments":&arguments[split..]}}]}),
    ] {
        body.push_str(&format!(
            "data: {}\n\n",
            json!({"choices":[{"index":0,"delta":delta,"finish_reason":null}]})
        ));
    }
    body.push_str("data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\ndata: [DONE]\n\n");
    body
}
