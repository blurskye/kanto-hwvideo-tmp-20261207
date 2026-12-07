//! Optional Linux thumbnail projection using the host's FFmpeg. No network,
//! playlists, external MOV tracks, user paths or shell interpolation are allowed.
use base64::{engine::general_purpose::STANDARD, Engine as _};
use std::{
    collections::VecDeque,
    fs::File,
    os::fd::AsRawFd,
    process::Stdio,
    sync::{Arc, Mutex},
};
use tokio::io::AsyncReadExt;

static DECODERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
static CACHE: Mutex<VecDeque<(String, String)>> = Mutex::new(VecDeque::new());

pub(crate) async fn render(
    file: Arc<File>,
    content_type: &str,
    hash: &str,
    expanded: bool,
) -> Option<String> {
    let edge = if expanded { 1920 } else { 256 };
    let budget = if expanded {
        kanto_contracts::attachments::ATTACHMENT_EXPANDED_PREVIEW_BYTES
    } else {
        kanto_contracts::attachments::ATTACHMENT_PREVIEW_BYTES
    };
    let png_bytes = budget / 4 * 3;
    let format = match content_type {
        "video/mp4" | "video/quicktime" | "video/3gpp" | "video/3gpp2" => "mov",
        "video/webm" | "video/x-matroska" => "matroska",
        "video/x-msvideo" => "avi",
        "video/mpeg" => "mpeg",
        "video/mp2t" => "mpegts",
        _ => return None,
    };
    let key = format!("{format}:{hash}:{edge}");
    if let Some(png) = cached(&key) {
        return Some(png);
    }
    let _permit = DECODERS.acquire().await.ok()?;
    if let Some(png) = cached(&key) {
        return Some(png);
    }
    if file.metadata().ok()?.len() > super::MAX_INPUT_BYTES {
        return None;
    }
    let png = tokio::time::timeout(std::time::Duration::from_secs(8), async {
        let edges: &[u32] = if expanded {
            &[1920, 960, 480, 256]
        } else {
            &[256]
        };
        for &edge in edges {
            if let Some(png) = frame(&file, format, edge, png_bytes).await {
                return Some(png);
            }
        }
        None
    })
    .await
    .ok()??;
    if let Ok(mut cache) = CACHE.lock() {
        cache.retain(|(cached, _)| cached != &key);
        cache.push_back((key, png.clone()));
        while cache.len() > 32
            || cache.iter().map(|(_, png)| png.len()).sum::<usize>() > 16 * 1024 * 1024
        {
            cache.pop_front();
        }
    }
    Some(png)
}

fn cached(key: &str) -> Option<String> {
    CACHE
        .lock()
        .ok()?
        .iter()
        .find(|(cached, _)| cached == key)
        .map(|(_, png)| png.clone())
}

async fn frame(file: &File, format: &str, edge: u32, png_bytes: usize) -> Option<String> {
    let mut command = tokio::process::Command::new("ffmpeg");
    command.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostdin",
        "-max_alloc",
        "67108864",
        "-threads",
        "1",
        "-probesize",
        "8388608",
        "-analyzeduration",
        "2000000",
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
        format,
        "-f",
        format,
    ]);
    if format == "mov" {
        command.args(["-enable_drefs", "0", "-use_absolute_path", "0"]);
    }
    // Reopen read-only: the decoder cannot write through its inherited stdin
    // into the verified payload cache. Neither open changes the upload cursor.
    let input = File::open(format!("/proc/self/fd/{}", file.as_raw_fd())).ok()?;
    command
        .args([
            "-i",
            "/proc/self/fd/0",
            "-map",
            "0:v:0",
            "-an",
            "-sn",
            "-dn",
            "-filter_threads",
            "1",
            "-vf",
            &format!(
                "scale='min({edge},iw)':'min({edge},ih)':force_original_aspect_ratio=decrease"
            ),
            "-frames:v",
            "1",
            "-threads",
            "1",
            "-f",
            "image2pipe",
            "-c:v",
            "png",
            "pipe:1",
        ])
        .stdin(Stdio::from(input))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = command.spawn().ok()?;
    let mut bytes = Vec::new();
    child
        .stdout
        .take()?
        .take((png_bytes + 1) as u64)
        .read_to_end(&mut bytes)
        .await
        .ok()?;
    if bytes.len() > png_bytes || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let _ = child.kill().await;
        return None;
    }
    if !child.wait().await.ok()?.success() {
        return None;
    }
    Some(STANDARD.encode(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    #[ignore = "Requires host FFmpeg; run during native media acceptance"]
    async fn real_video_thumbnail_is_bounded_cached_and_does_not_move_source_cursor() {
        use std::io::Seek;
        let root =
            std::env::temp_dir().join(format!("kanto-video-preview-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("fixture.mp4");
        let status = tokio::process::Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=640x360:rate=10",
                "-t",
                "0.2",
                "-threads",
                "1",
                "-c:v",
                "mpeg4",
            ])
            .arg(&path)
            .status()
            .await
            .expect("Video-preview acceptance needs the host FFmpeg");
        assert!(status.success());
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        file.seek(std::io::SeekFrom::Start(17)).unwrap();
        let file = Arc::new(file);
        let hash = uuid::Uuid::new_v4().to_string();
        let png = render(file.clone(), "video/mp4", &hash, false)
            .await
            .unwrap();
        let image = image::load_from_memory(&STANDARD.decode(&png).unwrap()).unwrap();
        assert_eq!((image.width(), image.height()), (256, 144));
        assert_eq!(file.try_clone().unwrap().stream_position().unwrap(), 17);
        assert_eq!(
            render(file.clone(), "video/mp4", &hash, false)
                .await
                .as_ref(),
            Some(&png)
        );
        let expanded = render(file.clone(), "video/mp4", &hash, true)
            .await
            .unwrap();
        let image = image::load_from_memory(&STANDARD.decode(expanded).unwrap()).unwrap();
        assert_eq!((image.width(), image.height()), (640, 360));
        assert_eq!(
            render(file.clone(), "video/mp4", &hash, false)
                .await
                .as_ref(),
            Some(&png)
        );
        assert!(render(file, "application/x-mpegURL", "unsupported", true)
            .await
            .is_none());
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
