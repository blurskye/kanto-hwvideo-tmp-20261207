//! The pages the suite measures on, served from this machine: the input fixture, a long
//! article page with a video that can loop on it, a tone, the sound page (an audio element
//! and a Web Audio tone), and the sound-and-picture sync video. The fixture page posts when its input events arrived and painted, which the
//! suite turns into this machine's clock.
use anyhow::{Context as _, Result};
use serde_json::Value;
use std::{
    path::Path,
    sync::{Arc, Mutex},
};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::{TcpListener, TcpStream},
};

const FIXTURE: &str = include_str!("fixture.html");
const SYNC: &str = include_str!("sync.html");
const LONG: &str = include_str!("long.html");
const SOUND: &str = include_str!("sound.html");
const MAX_REQUEST: usize = 4 * 1024 * 1024;

pub struct Fixture {
    pub origin: String,
    reports: Arc<Mutex<Vec<Value>>>,
}

impl Fixture {
    /// Serves the pages on a loopback port. Without a sync video, the sync page plays
    /// nothing; without a loop video, the long page animates a canvas in its place.
    pub async fn start(sync_video: Option<&Path>, loop_video: Option<&Path>) -> Result<Self> {
        let read = |path: Option<&Path>, what: &str| -> Result<Vec<u8>> {
            match path {
                Some(path) => std::fs::read(path)
                    .with_context(|| format!("The {what} {} is missing.", path.display())),
                None => Ok(Vec::new()),
            }
        };
        let media = Arc::new(Media {
            sync: read(sync_video, "sync video")?,
            looping: read(loop_video, "loop video")?,
            tone: tone_wav(48_000, 440.0),
            tone44: tone_wav(44_100, 440.0),
        });
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let origin = format!("http://127.0.0.1:{}", listener.local_addr()?.port());
        let reports = Arc::new(Mutex::new(Vec::new()));
        let shared = reports.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (media, reports) = (media.clone(), shared.clone());
                tokio::spawn(async move {
                    let _ = serve(stream, &media, &reports).await;
                });
            }
        });
        Ok(Self { origin, reports })
    }

    /// Every report the pages posted so far, oldest first.
    pub fn reports(&self) -> Vec<Value> {
        self.reports.lock().expect("reports").clone()
    }

    pub fn clear(&self) {
        self.reports.lock().expect("reports").clear();
    }
}

/// The media the pages play.
struct Media {
    sync: Vec<u8>,
    looping: Vec<u8>,
    tone: Vec<u8>,
    /// The sound page's audio element plays this one, so the engine resamples it.
    tone44: Vec<u8>,
}

async fn serve(mut stream: TcpStream, media: &Media, reports: &Mutex<Vec<Value>>) -> Result<()> {
    let mut data = Vec::new();
    let mut buffer = [0u8; 16 * 1024];
    let head_end = loop {
        let read = stream.read(&mut buffer).await?;
        anyhow::ensure!(read > 0, "closed");
        data.extend_from_slice(&buffer[..read]);
        if let Some(at) = data.windows(4).position(|window| window == b"\r\n\r\n") {
            break at + 4;
        }
        anyhow::ensure!(data.len() < MAX_REQUEST, "request too large");
    };
    let head = String::from_utf8_lossy(&data[..head_end]).to_string();
    let mut lines = head.lines();
    let mut request = lines.next().unwrap_or_default().split_whitespace();
    let (method, path) = (
        request.next().unwrap_or_default().to_owned(),
        request.next().unwrap_or_default().to_owned(),
    );
    let length = lines
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.trim().eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse::<usize>().ok())
        .unwrap_or(0)
        .min(MAX_REQUEST);
    while data.len() < head_end + length {
        let read = stream.read(&mut buffer).await?;
        anyhow::ensure!(read > 0, "closed");
        data.extend_from_slice(&buffer[..read]);
    }
    // Each visit adds a query so the engine never shows a kept copy.
    let path = path.split('?').next().unwrap_or_default();
    let (status, kind, body): (&str, &str, &[u8]) = match (method.as_str(), path) {
        ("POST", "/report") => {
            if let Ok(value) = serde_json::from_slice::<Value>(&data[head_end..head_end + length]) {
                reports.lock().expect("reports").push(value);
            }
            ("204 No Content", "text/plain", b"")
        }
        ("GET", "/" | "/cancel") => ("200 OK", "text/html; charset=utf-8", FIXTURE.as_bytes()),
        ("GET", "/long") => ("200 OK", "text/html; charset=utf-8", LONG.as_bytes()),
        ("GET", "/sync") => ("200 OK", "text/html; charset=utf-8", SYNC.as_bytes()),
        ("GET", "/sound") => ("200 OK", "text/html; charset=utf-8", SOUND.as_bytes()),
        ("GET", "/sync.webm") => ("200 OK", "video/webm", media.sync.as_slice()),
        ("GET", "/loop.webm") if !media.looping.is_empty() => {
            ("200 OK", "video/webm", media.looping.as_slice())
        }
        ("GET", "/tone.wav") => ("200 OK", "audio/wav", media.tone.as_slice()),
        ("GET", "/tone44.wav") => ("200 OK", "audio/wav", media.tone44.as_slice()),
        _ => ("404 Not Found", "text/plain", b"not found"),
    };
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nAccept-Ranges: none\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.shutdown().await?;
    Ok(())
}

/// Two seconds of a `pitch` Hz tone at half volume, mono 16-bit WAV at `rate`.
fn tone_wav(rate: u32, pitch: f64) -> Vec<u8> {
    let samples = rate as usize * 2;
    let mut wav = Vec::with_capacity(44 + samples * 2);
    let data_size = (samples * 2) as u32;
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_size).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_size.to_le_bytes());
    for index in 0..samples {
        let phase = index as f64 * pitch * std::f64::consts::TAU / f64::from(rate);
        wav.extend_from_slice(&((phase.sin() * 16_000.0) as i16).to_le_bytes());
    }
    wav
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tones_are_whole_wav_files_at_their_pitch() {
        for rate in [48_000, 44_100] {
            let wav = tone_wav(rate, 440.0);
            assert_eq!(&wav[..4], b"RIFF");
            assert_eq!(wav.len(), 44 + rate as usize * 2 * 2);
            assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), rate);
            assert_eq!(
                u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize,
                wav.len() - 44
            );
            let samples: Vec<f64> = wav[44..44 + 9_600]
                .chunks_exact(2)
                .map(|pair| f64::from(i16::from_le_bytes([pair[0], pair[1]])))
                .collect();
            assert!(crate::pitch::tone_share(&samples, f64::from(rate), 440.0) > 0.95);
        }
    }

    #[tokio::test]
    async fn pages_are_served_and_reports_are_kept() {
        let fixture = Fixture::start(None, None).await.unwrap();
        let mut stream = TcpStream::connect(fixture.origin.trim_start_matches("http://"))
            .await
            .unwrap();
        let body = br#"{"t":"layout","vw":1280}"#;
        let request = format!(
            "POST /report HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        stream.write_all(body).await.unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).await.unwrap();
        assert!(reply.starts_with("HTTP/1.1 204"));
        assert_eq!(fixture.reports()[0]["vw"], 1280);

        let mut stream = TcpStream::connect(fixture.origin.trim_start_matches("http://"))
            .await
            .unwrap();
        stream
            .write_all(b"GET /?visit=3 HTTP/1.1\r\nHost: x\r\n\r\n")
            .await
            .unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).await.unwrap();
        assert!(reply.contains("Kanto latency fixture"));

        let get = |path: &'static str| {
            let origin = fixture.origin.clone();
            async move {
                let mut stream = TcpStream::connect(origin.trim_start_matches("http://"))
                    .await
                    .unwrap();
                stream
                    .write_all(format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes())
                    .await
                    .unwrap();
                let mut reply = String::new();
                stream.read_to_string(&mut reply).await.unwrap();
                reply
            }
        };
        assert!(get("/long?video=1&visit=4")
            .await
            .contains("Kanto long page"));
        assert!(get("/sound?visit=5").await.contains("Kanto sound fixture"));
        // Without a loop video the long page animates a canvas instead.
        assert!(get("/loop.webm").await.starts_with("HTTP/1.1 404"));
    }

    #[tokio::test]
    async fn the_loop_video_is_served_when_given() {
        let path = std::env::temp_dir().join(format!("kanto-loop-{}.webm", std::process::id()));
        std::fs::write(&path, b"webm bytes").unwrap();
        let fixture = Fixture::start(None, Some(&path)).await.unwrap();
        let _ = std::fs::remove_file(&path);
        let mut stream = TcpStream::connect(fixture.origin.trim_start_matches("http://"))
            .await
            .unwrap();
        stream
            .write_all(b"GET /loop.webm HTTP/1.1\r\nHost: x\r\n\r\n")
            .await
            .unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).await.unwrap();
        assert!(reply.starts_with("HTTP/1.1 200"));
        assert!(reply.contains("video/webm"));
        assert!(reply.ends_with("webm bytes"));
    }
}
