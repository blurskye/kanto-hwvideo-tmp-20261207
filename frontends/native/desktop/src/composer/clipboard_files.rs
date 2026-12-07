//! Linux file-manager clipboard payloads. Plain clipboard text is never treated as a path.
use super::attachments::PickedFile;

#[cfg(target_os = "linux")]
fn command() -> Option<(std::path::PathBuf, &'static [&'static str])> {
    use std::os::unix::fs::PermissionsExt;
    let (binary, args): (_, &'static [&'static str]) =
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            ("wl-paste", &["--no-newline", "--type", "text/uri-list"])
        } else if std::env::var_os("DISPLAY").is_some() {
            (
                "xclip",
                &[
                    "-selection",
                    "clipboard",
                    "-out",
                    "-target",
                    "text/uri-list",
                ],
            )
        } else {
            return None;
        };
    let executable = std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(binary))
        .find(|path| {
            path.metadata()
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })?;
    Some((executable, args))
}

pub(crate) fn available() -> bool {
    #[cfg(target_os = "linux")]
    return command().is_some();
    #[cfg(not(target_os = "linux"))]
    false
}

#[derive(Debug)]
pub(crate) enum PasteRefused {
    InvalidList,
    TooManyFiles,
    TooLarge,
    Unreadable,
}

impl PasteRefused {
    pub(crate) fn notice(&self) -> &'static str {
        match self {
            Self::InvalidList => "Invalid file list.",
            Self::TooManyFiles => "Too many files.",
            Self::TooLarge => "Files are too large.",
            Self::Unreadable => "Couldn't open pasted files.",
        }
    }
}

/// Return None when there is no readable file-list target, or a refusal if its contents
/// cannot be attached.
pub(crate) async fn acquire() -> Result<Option<Vec<PickedFile>>, PasteRefused> {
    #[cfg(target_os = "linux")]
    {
        use tokio::io::AsyncReadExt;

        let Some((program, args)) = command() else {
            return Ok(None);
        };
        let Ok(mut child) = tokio::process::Command::new(program)
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
        else {
            return Ok(None);
        };
        let Some(stdout) = child.stdout.take() else {
            return Ok(None);
        };
        let mut reader = stdout.take(65_537);
        let result = tokio::time::timeout(std::time::Duration::from_secs(1), async {
            let mut bytes = Vec::new();
            reader.read_to_end(&mut bytes).await.ok()?;
            if bytes.len() > 65_536 {
                return Some(Err(PasteRefused::TooLarge));
            }
            child.wait().await.ok()?.success().then_some(Ok(bytes))
        })
        .await;
        let Ok(Some(result)) = result else {
            return Ok(None);
        };
        let bytes = result?;
        let paths = parse(&bytes)?;
        super::attachments::acquire_files(paths, Some(20 * 1024 * 1024))
            .await
            .map(Some)
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::FileTooLarge {
                    PasteRefused::TooLarge
                } else {
                    PasteRefused::Unreadable
                }
            })
    }
    #[cfg(not(target_os = "linux"))]
    Ok(None)
}

#[cfg(target_os = "linux")]
fn parse(bytes: &[u8]) -> Result<Vec<std::path::PathBuf>, PasteRefused> {
    let mut paths = Vec::new();
    let list = std::str::from_utf8(bytes).map_err(|_| PasteRefused::InvalidList)?;
    for line in list.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let url = url::Url::parse(line).map_err(|_| PasteRefused::InvalidList)?;
        if url.scheme() != "file"
            || url.query().is_some()
            || url.fragment().is_some()
            || url.host_str().is_some_and(|host| host != "localhost")
        {
            return Err(PasteRefused::InvalidList);
        }
        let path = url.to_file_path().map_err(|_| PasteRefused::InvalidList)?;
        if !path.is_absolute() || path.file_name().is_none() {
            return Err(PasteRefused::InvalidList);
        }
        if !paths.contains(&path) {
            if paths.len() >= 8 {
                return Err(PasteRefused::TooManyFiles);
            }
            paths.push(path);
        }
    }
    if paths.is_empty() {
        return Err(PasteRefused::InvalidList);
    }
    Ok(paths)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn uri_list_accepts_only_local_files_and_deduplicates_them() {
        let paths =
            parse(b"# files\r\nfile:///tmp/a%20b.txt\r\nfile:///tmp/a%20b.txt\r\n").unwrap();
        assert_eq!(paths, [std::path::PathBuf::from("/tmp/a b.txt")]);
        for source in [
            "/tmp/a.txt",
            "https://example.org/a.txt",
            "file://host/tmp/a.txt",
        ] {
            assert!(matches!(
                parse(source.as_bytes()),
                Err(PasteRefused::InvalidList)
            ));
        }
    }
}
