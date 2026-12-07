use super::*;

pub(super) fn website_scroll_snapshot_command(
    args: &[String],
    options: &GlobalOptions,
    client: &DaemonClient,
) -> Result<String, DaemonError> {
    let mut payload = json!({});
    let mut initial_wait = None;
    let mut viewport = None;
    let mut positional: Vec<String> = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        match arg {
            "--url" | "--output-dir" | "--initial-wait" | "--viewport" | "--asset-wait"
            | "--tail-frames" | "--distance" | "--step" | "--steps" | "--delay" | "--columns"
            | "--frames-per-sheet" | "--frame-format" | "--frame-quality" | "--direction"
            | "--selector" | "--frame-dir" => {
                let key: String = match arg {
                    "--step" => "distance".to_string(),
                    _ => arg.trim_start_matches("--").replace('-', "_"),
                };
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| bad_request(format!("{arg} requires a value")))?;
                match key.as_str() {
                    "viewport" => viewport = Some(value.clone()),
                    "initial_wait" => {
                        initial_wait = Some(
                            value
                                .parse::<i64>()
                                .map_err(|_| bad_request("--initial-wait requires an integer"))?,
                        )
                    }
                    "url" | "output_dir" | "frame_format" | "direction" | "selector"
                    | "frame_dir" => payload[key.as_str()] = json!(value),
                    _ => {
                        payload[key.as_str()] = json!(value
                            .parse::<i64>()
                            .map_err(|_| bad_request(format!("{arg} requires an integer")))?)
                    }
                }
            }
            "--dense" => payload["dense"] = json!(true),
            "--preload-assets" => payload["preload_assets"] = json!(true),
            "--no-preload-assets" => payload["preload_assets"] = json!(false),
            "--no-overview" => payload["overview"] = json!(false),
            "--hide-cookie-banners" => payload["dismiss_cookie_banners"] = json!(true),
            "--keep-cookie-banners" => payload["dismiss_cookie_banners"] = json!(false),
            "--start-top" => payload["start_top"] = json!(true),
            "--reload" => payload["reload"] = json!(true),
            "--force-reveal-hidden" => payload["force_reveal_hidden"] = json!(true),
            "--no-sync-viewport" => payload["sync_viewport"] = json!(false),
            "--no-labels" => payload["labels"] = json!(false),
            "--no-frames" => payload["keep_frames"] = json!(false),
            "-h" | "--help" => return Ok(scroll_snapshot_usage()),
            other if other.starts_with('-') => {
                return Err(bad_request(format!(
                    "Unknown website-scroll-snapshot option {other}\n{}",
                    scroll_snapshot_usage().trim_end()
                )));
            }
            other => positional.push(other.to_string()),
        }
        index += 1;
    }

    if positional.len() > 1 {
        return Err(bad_request(
            "website-scroll-snapshot accepts at most one output path or directory",
        ));
    }
    if !positional.is_empty() && payload.get("output_dir").is_some() {
        return Err(bad_request(
            "Use either a positional output path/directory or --output-dir, not both",
        ));
    }
    let dense = payload
        .get("dense")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if dense {
        for (k, v) in [
            ("distance", 80),
            ("steps", 256),
            ("delay_ms", 80),
            ("columns", 3),
            ("frames_per_sheet", 12),
            ("frame_quality", 85),
        ] {
            if payload.get(k).is_none() {
                payload[k] = json!(v);
            }
        }
        if payload.get("frame_format").is_none() {
            payload["frame_format"] = json!("jpeg");
        }
    }
    let distance = payload
        .get("distance")
        .and_then(|v| v.as_i64())
        .unwrap_or(80);
    let steps = payload.get("steps").and_then(|v| v.as_i64()).unwrap_or(256);
    let delay_ms = payload
        .get("delay_ms")
        .and_then(|v| v.as_i64())
        .unwrap_or(80);
    let columns = payload.get("columns").and_then(|v| v.as_i64()).unwrap_or(3);
    let frames_per_sheet = payload
        .get("frames_per_sheet")
        .and_then(|v| v.as_i64())
        .unwrap_or(12);
    let frame_format = payload
        .get("frame_format")
        .and_then(|v| v.as_str())
        .unwrap_or("jpeg")
        .to_string();
    let frame_quality = payload
        .get("frame_quality")
        .and_then(|v| v.as_i64())
        .unwrap_or(85);
    let initial_wait_ms = initial_wait.unwrap_or(0);
    if initial_wait.is_some() {
        payload["initial_wait_ms"] = json!(initial_wait_ms);
    }
    let asset_wait_ms = payload
        .get("asset_wait_ms")
        .and_then(|v| v.as_i64())
        .unwrap_or(500);
    let tail_frames = payload
        .get("tail_frames")
        .and_then(|v| v.as_i64())
        .unwrap_or(8);
    let viewport_text = viewport
        .as_deref()
        .unwrap_or("1920x1080")
        .to_lowercase()
        .replace('×', "x");
    let (viewport_width, viewport_height) = viewport_text
        .split_once('x')
        .and_then(|(w, h)| Some((w.parse::<i64>().ok()?, h.parse::<i64>().ok()?)))
        .ok_or_else(|| {
            bad_request("--viewport must use the WIDTHxHEIGHT form, for example 1920x1080")
        })?;
    let direction = payload
        .get("direction")
        .and_then(|v| v.as_str())
        .unwrap_or("down")
        .to_string();

    // validation
    if !(0..=120_000).contains(&initial_wait_ms) {
        return Err(bad_request(
            "--initial-wait must be between 0 and 120000 milliseconds",
        ));
    }
    if !(0..=60_000).contains(&asset_wait_ms) {
        return Err(bad_request(
            "--asset-wait must be between 0 and 60000 milliseconds",
        ));
    }
    if !(0..=64).contains(&tail_frames) {
        return Err(bad_request("--tail-frames must be between 0 and 64"));
    }
    if !(320..=7680).contains(&viewport_width) || !(240..=4320).contains(&viewport_height) {
        return Err(bad_request(
            "--viewport dimensions are outside the supported range",
        ));
    }
    if distance <= 0 {
        return Err(bad_request("--distance must be greater than zero"));
    }
    if !(1..=8192).contains(&steps) {
        return Err(bad_request("--steps must be between 1 and 8192"));
    }
    if !(0..=30_000).contains(&delay_ms) {
        return Err(bad_request(
            "--delay must be between 0 and 30000 milliseconds",
        ));
    }
    if !(1..=12).contains(&columns) {
        return Err(bad_request("--columns must be between 1 and 12"));
    }
    if frames_per_sheet != 0 && !(1..=64).contains(&frames_per_sheet) {
        return Err(bad_request("--frames-per-sheet must be between 1 and 64"));
    }
    if frame_format != "png" && frame_format != "jpeg" && frame_format != "jpg" {
        return Err(bad_request("--frame-format must be png or jpeg"));
    }
    if !(1..=100).contains(&frame_quality) {
        return Err(bad_request("--frame-quality must be between 1 and 100"));
    }
    if direction != "down" && direction != "up" {
        return Err(bad_request("--direction must be down or up"));
    }

    let timestamp = chrono_like_timestamp();
    let output_dir_value = payload
        .get("output_dir")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let positional_path = positional.first().map(PathBuf::from);
    let positional_is_dir = positional_path
        .as_ref()
        .map(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .map(|e| !matches!(e.to_lowercase().as_str(), "png" | "jpg" | "jpeg"))
                .unwrap_or(true)
        })
        .unwrap_or(true);
    let output_path = if output_dir_value.is_some()
        || positional_is_dir
        || positional_path.is_none()
    {
        let output_dir = if let Some(dir) = &output_dir_value {
            std::path::absolute(PathBuf::from(dir)).unwrap_or_else(|_| PathBuf::from(dir))
        } else if let Some(path) = &positional_path {
            std::path::absolute(path.clone()).unwrap_or_else(|_| path.clone())
        } else {
            std::path::absolute(PathBuf::from(format!(
                ".tmp/scroll-snapshots/capture-{timestamp}"
            )))
            .unwrap_or_else(|_| PathBuf::from(format!(".tmp/scroll-snapshots/capture-{timestamp}")))
        };
        payload["output_dir"] = json!(output_dir.to_string_lossy());
        if payload.get("frame_dir").is_none() {
            payload["frame_dir"] = json!(output_dir.join("frames"));
        }
        payload["manifest_path"] = json!(output_dir.join("manifest.json"));
        output_dir.join("compact").join("snapshot.png")
    } else {
        let path = positional_path.clone().unwrap();
        std::path::absolute(&path).unwrap_or(path)
    };
    let suffix = output_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
        .unwrap_or_default();
    if !matches!(suffix.as_str(), "png" | "jpg" | "jpeg") {
        return Err(bad_request(
            "website-scroll-snapshot output must end in .png, .jpg, or .jpeg",
        ));
    }
    payload["path"] = json!(output_path.to_string_lossy());
    if let Some(frame_dir) = payload.get("frame_dir").and_then(|v| v.as_str()) {
        payload["frame_dir"] = json!(PathBuf::from(frame_dir));
    }
    if viewport.is_some() {
        payload["viewport_width"] = json!(viewport_width);
        payload["viewport_height"] = json!(viewport_height);
    }
    if payload.get("url").and_then(Value::as_str).is_some() {
        let mut open_payload = json!({});
        open_payload["launch_options"] = options.launch_options.clone();
        open_payload["context_options"] = options.context_options.clone();
        client
            .execute(&options.session, "open", &open_payload)
            .map_err(to_daemon_error)?;
    }
    let configured_timeout = client.config.request_timeout_seconds;
    let estimated_timeout = 180.0
        + initial_wait_ms as f64 / 1000.0
        + (steps + tail_frames) as f64
            * (delay_ms as f64 / 1000.0 + asset_wait_ms as f64 / 1000.0 + 20.0);
    let operation_timeout = configured_timeout
        .max(estimated_timeout)
        .min(crate::capabilities::MAX_OPERATION_TIMEOUT_SECONDS);
    for parser_only in ["asset_wait", "delay", "dense"] {
        payload
            .as_object_mut()
            .expect("capture payload object")
            .remove(parser_only);
    }
    payload["operation_timeout_seconds"] = json!(operation_timeout);
    let result = client
        .execute_with_timeout(
            &options.session,
            "website-scroll-snapshot",
            &payload,
            operation_timeout,
        )
        .map_err(to_daemon_error)?;
    Ok(format_cli_result(
        options,
        "website-scroll-snapshot",
        &result,
    ))
}

pub(super) fn chrono_like_timestamp() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs();
    let days = secs / 86400;
    let (y, m, d) = civil_from_days(days as i64);
    let rem = secs % 86400;
    let (h, mi, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    format!("{y:04}{m:02}{d:02}-{h:02}{mi:02}{s:02}")
}

pub(super) fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as i64;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as i64;
    (if m <= 2 { y + 1 } else { y }, m, d)
}
