//! Bounded loopback OAuth callbacks; browser preconnections do not consume a login.
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

pub(super) async fn receive(
    listener: TcpListener,
    state: &str,
    path: &'static str,
) -> Result<String, String> {
    let mut requests = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept(), if requests.len() < 32 => {
                let (stream, _) = accepted.map_err(|error| error.to_string())?;
                let state = state.to_owned();
                requests.spawn(async move {
                    tokio::time::timeout(Duration::from_secs(10), answer(stream, &state, path)).await.ok().flatten()
                });
            }
            Some(finished) = requests.join_next() => {
                if let Ok(Some(result)) = finished { return result; }
            }
        }
    }
}

async fn answer(mut stream: TcpStream, state: &str, path: &str) -> Option<Result<String, String>> {
    let mut request = Vec::new();
    let mut chunk = [0; 1024];
    while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
        let remaining = (16 * 1024_usize).checked_sub(request.len())?;
        if remaining == 0 {
            return None;
        }
        let size = stream.read(&mut chunk[..remaining.min(1024)]).await.ok()?;
        if size == 0 {
            return None;
        }
        request.extend_from_slice(&chunk[..size]);
    }
    let target = std::str::from_utf8(&request)
        .ok()?
        .lines()
        .next()?
        .strip_prefix("GET ")?
        .split_whitespace()
        .next()?;
    let url = url::Url::parse(&format!("http://localhost{target}")).ok()?;
    let result = (|| {
        if url.path() != path {
            return None;
        }
        let mut received_state = None;
        let mut result = None;
        for (key, value) in url.query_pairs() {
            match key.as_ref() {
                "state" if received_state.is_none() => received_state = Some(value),
                "code" if result.is_none() && !value.is_empty() => {
                    result = Some(Ok(value.into_owned()));
                }
                "error" if result.is_none() && !value.is_empty() => {
                    result = Some(Err("Provider authorization was rejected.".into()));
                }
                "state" | "code" | "error" => return None,
                _ => {}
            }
        }
        if received_state.as_deref() == Some(state) {
            result
        } else {
            None
        }
    })();
    let (status, body) = match &result {
        Some(Ok(_)) => (
            "200 OK",
            "Authorization callback received. You can close this window.",
        ),
        Some(Err(_)) => (
            "400 Bad Request",
            "Provider authorization was rejected. Return to Kanto to try again.",
        ),
        None => (
            "400 Bad Request",
            "This request does not match the pending sign-in.",
        ),
    };
    let response = format!("HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    let _ = stream.write_all(response.as_bytes()).await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn denied_callback_shows_failure_and_fails_sign_in() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let pending = tokio::spawn(receive(listener, "expected", "/oauth-callback"));
        let mut socket = TcpStream::connect(address).await.unwrap();
        socket.write_all(b"GET /oauth-callback?state=expected&error=access_denied HTTP/1.1\r\nHost: localhost\r\n\r\n").await.unwrap();
        let mut response = String::new();
        socket.read_to_string(&mut response).await.unwrap();
        assert!(response.starts_with("HTTP/1.1 400"));
        assert!(response.contains("authorization was rejected"));
        assert!(!response.contains("callback received"));
        assert!(pending.await.unwrap().unwrap_err().contains("rejected"));
    }

    #[tokio::test]
    async fn idle_invalid_and_fragmented_requests_do_not_consume_login() {
        for path in ["/callback", "/oauth2callback", "/oauth-callback"] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let pending = tokio::spawn(receive(listener, "expected", path));
            let _silent = TcpStream::connect(address).await.unwrap();
            for target in [
                "/favicon.ico",
                path,
                &format!("{path}?state=wrong&code=bad"),
                &format!("{path}?state=expected"),
                &format!("{path}?state=wrong&state=expected&code=bad"),
                &format!("{path}?state=expected&code=bad&code=other"),
                &format!("{path}?state=expected&code=bad&error=access_denied"),
                &format!("{path}?state=expected&error="),
            ] {
                let mut socket = TcpStream::connect(address).await.unwrap();
                socket
                    .write_all(
                        format!("GET {target} HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes(),
                    )
                    .await
                    .unwrap();
                let mut response = String::new();
                socket.read_to_string(&mut response).await.unwrap();
                assert!(response.starts_with("HTTP/1.1 400"));
                assert!(!pending.is_finished());
            }
            let mut socket = TcpStream::connect(address).await.unwrap();
            socket
                .write_all(format!("GET {path}?state=expected&code=good HTTP/1.1\r\n").as_bytes())
                .await
                .unwrap();
            tokio::task::yield_now().await;
            socket.write_all(b"Host: localhost\r\n\r\n").await.unwrap();
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(2), pending)
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap(),
                "good"
            );
        }
    }
}
