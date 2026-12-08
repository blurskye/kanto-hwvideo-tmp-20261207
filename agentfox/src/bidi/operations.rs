use super::launch::*;
use super::*;

pub(crate) const INTERNAL_SANDBOX: &str = "agentfox";

/// A same-document Firefox Xray realm for daemon-owned scripts. Never fall
/// back to the page realm if the sandbox fails.
pub(crate) fn internal_target(context: &str) -> Value {
    json!({"context": context, "sandbox": INTERNAL_SANDBOX})
}

pub(crate) fn substitute_active_context(value: &mut Value, context: &str) -> Result<(), String> {
    substitute_context(value, context)
}

pub(crate) fn secure_output(path: &Path, bytes: &[u8]) -> Result<(), String> {
    write_screenshot(path, bytes)
}

pub(crate) fn secure_screenshot(path: &Path, bytes: &[u8]) -> Result<(), String> {
    secure_output(path, bytes)
}

pub(super) fn substitute_context(value: &mut Value, context: &str) -> Result<(), String> {
    match value {
        Value::String(text) if text == "$context" => *text = context.to_string(),
        Value::String(text) if text.contains("$context") => {
            return Err("$context must be a complete JSON string value".into());
        }
        Value::Array(values) => {
            for value in values {
                substitute_context(value, context)?;
            }
        }
        Value::Object(values) => {
            if values.keys().any(|key| key.contains("$context")) {
                return Err("$context cannot be used in a JSON object key".into());
            }
            for value in values.values_mut() {
                substitute_context(value, context)?;
            }
        }
        _ => {}
    }
    Ok(())
}

pub async fn raw(
    browser: &Path,
    profile: Option<&Path>,
    method: &str,
    mut params: Value,
) -> Result<Value, String> {
    if method.is_empty() || !method.contains('.') {
        return Err("raw BiDi method must be a non-empty module.command name".into());
    }
    if !params.is_object() {
        return Err("raw BiDi params must be a JSON object".into());
    }
    let render_mode = RenderMode::from_env()?;
    let launched = launch(
        browser,
        profile,
        render_mode,
        EngineTransport::Pipe,
        None,
        false,
        &crate::net::Config::default(),
    )
    .await?;
    let result = async {
        let context = initialize_session(&launched).await?;
        substitute_context(&mut params, &context)?;
        let result = launched.pipe.call(method, params).await?;
        Ok(json!({
            "context": context,
            "explicitSensitiveAccess": true,
            "method": method,
            "pipe": true,
            "result": result,
            "tcpListeners": launched.child.id().map(tcp_listener_count).unwrap_or_default(),
        }))
    }
    .await;
    finish(launched, result).await
}

pub(super) fn bytes_text(value: &Value) -> Option<String> {
    let kind = value.get("type")?.as_str()?;
    let content = value.get("value")?.as_str()?;
    match kind {
        "string" => Some(content.to_string()),
        "base64" => base64::engine::general_purpose::STANDARD
            .decode(content)
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok()),
        _ => None,
    }
}

pub(super) fn remote_string(value: &Value) -> Result<String, String> {
    value
        .get("result")
        .and_then(|result| result.get("value"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "native inspection script returned a non-string value".to_string())
}

pub(super) fn redact_url(raw: &str, include_sensitive: bool) -> String {
    if include_sensitive {
        return raw.to_string();
    }
    let Ok(mut parsed) = url::Url::parse(raw) else {
        return "<redacted-url>".into();
    };
    if !parsed.username().is_empty() {
        let _ = parsed.set_username("<redacted>");
    }
    if parsed.password().is_some() {
        let _ = parsed.set_password(Some("<redacted>"));
    }
    if parsed.query().is_some() {
        let names: Vec<String> = parsed.query_pairs().map(|(name, _)| name.into()).collect();
        parsed
            .query_pairs_mut()
            .clear()
            .extend_pairs(names.iter().map(|name| (name.as_str(), "<redacted>")));
    }
    if parsed.fragment().is_some() {
        parsed.set_fragment(Some("<redacted>"));
    }
    parsed.into()
}

pub(super) fn inspect_headers(value: Option<&Value>, include_sensitive: bool) -> Value {
    Value::Array(
        value
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|header| {
                Some(json!({
                    "name": header.get("name")?.as_str()?,
                    "value": if include_sensitive {
                        bytes_text(header.get("value")?).unwrap_or_else(|| "<binary>".into())
                    } else {
                        "<redacted>".into()
                    },
                }))
            })
            .collect(),
    )
}

pub(super) fn inspect_cookies(value: &Value, include_sensitive: bool) -> Value {
    let cookies = value
        .get("cookies")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|cookie| {
            json!({
                "domain": cookie.get("domain"),
                "expiry": cookie.get("expiry"),
                "httpOnly": cookie.get("httpOnly"),
                "name": cookie.get("name"),
                "path": cookie.get("path"),
                "sameSite": cookie.get("sameSite"),
                "secure": cookie.get("secure"),
                "size": cookie.get("size"),
                "value": if include_sensitive {
                    cookie.get("value").and_then(bytes_text).unwrap_or_else(|| "<binary>".into())
                } else {
                    "<redacted>".into()
                },
            })
        })
        .collect();
    Value::Array(cookies)
}

pub(super) fn redact_dom(value: &mut Value) {
    match value {
        Value::Array(values) => {
            for value in values {
                redact_dom(value);
            }
        }
        Value::Object(values) => {
            if values.contains_key("nodeValue") {
                values.insert("nodeValue".into(), Value::String("<redacted>".into()));
            }
            if let Some(Value::Object(attributes)) = values.get_mut("attributes") {
                for value in attributes.values_mut() {
                    *value = Value::String("<redacted>".into());
                }
            }
            for value in values.values_mut() {
                redact_dom(value);
            }
        }
        _ => {}
    }
}

pub(super) fn parse_json_result(value: &Value) -> Result<Value, String> {
    serde_json::from_str(&remote_string(value)?)
        .map_err(|error| format!("parse native inspection result: {error}"))
}

pub(super) fn redact_values(value: &mut Value) {
    if let Value::Object(values) = value {
        for value in values.values_mut() {
            *value = Value::String("<redacted>".into());
        }
    }
}

pub(super) async fn response_body(
    pipe: &BidiConnection,
    collector: &str,
    request: &str,
    include_sensitive: bool,
    remaining: &mut usize,
) -> Value {
    let result = pipe
        .call(
            "network.getData",
            json!({
                "collector": collector,
                "dataType": "response",
                "request": request,
            }),
        )
        .await;
    let Ok(result) = result else {
        return json!({"available": false, "reason": "unavailable"});
    };
    let Some(bytes_value) = result.get("bytes") else {
        return json!({"available": false, "reason": "missing bytes"});
    };
    let Some(kind) = bytes_value.get("type").and_then(Value::as_str) else {
        return json!({"available": false, "reason": "invalid bytes"});
    };
    let Some(raw) = bytes_value.get("value").and_then(Value::as_str) else {
        return json!({"available": false, "reason": "invalid bytes"});
    };
    let decoded = match kind {
        "string" => raw.as_bytes().to_vec(),
        "base64" => match base64::engine::general_purpose::STANDARD.decode(raw) {
            Ok(bytes) => bytes,
            Err(_) => return json!({"available": false, "reason": "invalid base64"}),
        },
        _ => return json!({"available": false, "reason": "unknown encoding"}),
    };
    let captured = decoded.len().min(MAX_BODY_BYTES).min(*remaining);
    *remaining -= captured;
    let content = &decoded[..captured];
    let value = if include_sensitive {
        if kind == "string" {
            String::from_utf8_lossy(content).into_owned()
        } else {
            base64::engine::general_purpose::STANDARD.encode(content)
        }
    } else {
        "<redacted>".into()
    };
    json!({
        "available": true,
        "capturedBytes": captured,
        "encoding": kind,
        "sha1": format!("{:x}", Sha1::digest(&decoded)),
        "size": decoded.len(),
        "source": "network.getData",
        "truncated": captured < decoded.len(),
        "value": value,
    })
}

pub async fn inspect(
    browser: &Path,
    profile: Option<&Path>,
    url: &str,
    include_sensitive: bool,
) -> Result<Value, String> {
    let parsed_url = url::Url::parse(url).map_err(|_| "inspection URL is invalid".to_string())?;
    if !matches!(parsed_url.scheme(), "http" | "https") {
        return Err("inspection URL must use http or https".into());
    }
    let host = parsed_url
        .host_str()
        .ok_or_else(|| "inspection URL has no host".to_string())?
        .to_string();
    let render_mode = RenderMode::from_env()?;
    let launched = launch(
        browser,
        profile,
        render_mode,
        EngineTransport::Pipe,
        None,
        false,
        &crate::net::Config::default(),
    )
    .await?;
    let result = tokio::time::timeout(Duration::from_secs(60), async {
        let context = initialize_session(&launched).await?;
        launched
            .pipe
            .call(
                "session.subscribe",
                json!({"contexts": [context], "events": ["network.responseCompleted"]}),
            )
            .await?;
        let collector = launched
            .pipe
            .call(
                "network.addDataCollector",
                json!({
                    "collectorType": "blob",
                    "contexts": [context],
                    "dataTypes": ["response"],
                    "maxEncodedDataSize": MAX_TOTAL_BODY_BYTES,
                }),
            )
            .await?
            .get("collector")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| "network.addDataCollector returned no collector".to_string())?;
        launched
            .pipe
            .call(
                "browsingContext.navigate",
                json!({"context": context, "url": url, "wait": "complete"}),
            )
            .await?;

        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let mut events = Vec::new();
        let mut network_truncated = false;
        while events.len() < MAX_INSPECT_REQUESTS {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                network_truncated = true;
                break;
            }
            let wait = EVENT_WAIT.min(remaining);
            let event = launched
                .pipe
                .next_event_method(wait, "network.responseCompleted")
                .await?;
            match event {
                Some(event) => events.push(event),
                None => break,
            }
        }
        if events.len() == MAX_INSPECT_REQUESTS {
            network_truncated = true;
        }

        let mut body_budget = MAX_TOTAL_BODY_BYTES;
        let mut network = Vec::new();
        for event in events {
            let Some(params) = event.get("params") else {
                continue;
            };
            let request = params.get("request").unwrap_or(&Value::Null);
            let response = params.get("response").unwrap_or(&Value::Null);
            let request_id = request.get("request").and_then(Value::as_str);
            let body = match request_id {
                Some(request_id) => {
                    response_body(
                        &launched.pipe,
                        &collector,
                        request_id,
                        include_sensitive,
                        &mut body_budget,
                    )
                    .await
                }
                None => json!({"available": false, "reason": "missing request id"}),
            };
            network.push(json!({
                "body": body,
                "context": params.get("context"),
                "request": {
                    "headers": inspect_headers(request.get("headers"), include_sensitive),
                    "id": request_id,
                    "method": request.get("method"),
                    "url": request.get("url").and_then(Value::as_str).map(|url| redact_url(url, include_sensitive)),
                },
                "response": {
                    "bodySize": response.get("bodySize"),
                    "fromCache": response.get("fromCache"),
                    "headers": inspect_headers(response.get("headers"), include_sensitive),
                    "mimeType": response.get("mimeType"),
                    "status": response.get("status"),
                    "statusText": response.get("statusText"),
                    "url": response.get("url").and_then(Value::as_str).map(|url| redact_url(url, include_sensitive)),
                },
            }));
        }

        let cookies = launched
            .pipe
            .call("storage.getCookies", json!({"filter": {"domain": host}}))
            .await?;
        let local_storage = launched
            .pipe
            .call(
                "script.evaluate",
                json!({
                    "awaitPromise": false,
                    "expression": "JSON.stringify(Object.fromEntries(Object.keys(localStorage).sort().map(key => [key, localStorage.getItem(key)])))",
                    "resultOwnership": "none",
                    "target": internal_target(&context),
                }),
            )
            .await?;
        let mut local_storage = parse_json_result(&local_storage)?;
        if !include_sensitive {
            redact_values(&mut local_storage);
        }
        let forms = launched
            .pipe
            .call(
                "script.evaluate",
                json!({
                    "awaitPromise": false,
                    "expression": "JSON.stringify([...document.querySelectorAll('input, textarea, select')].map((element, index) => ({index, tag: element.localName, type: element.type || null, id: element.id || null, name: element.name || null, value: element.value})))",
                    "resultOwnership": "none",
                    "target": internal_target(&context),
                }),
            )
            .await?;
        let mut forms = parse_json_result(&forms)?;
        if !include_sensitive {
            if let Some(forms) = forms.as_array_mut() {
                for form in forms {
                    if let Some(value) = form.get_mut("value") {
                        *value = Value::String("<redacted>".into());
                    }
                }
            }
        }
        let dom = launched
            .pipe
            .call(
                "script.evaluate",
                json!({
                    "awaitPromise": false,
                    "expression": "document",
                    "resultOwnership": "none",
                    "serializationOptions": {
                        "includeShadowTree": "all",
                        "maxDomDepth": MAX_DOM_DEPTH,
                        "maxObjectDepth": 1,
                    },
                    "target": internal_target(&context),
                }),
            )
            .await?;
        let mut dom = dom.get("result").cloned().unwrap_or(Value::Null);
        if !include_sensitive {
            redact_dom(&mut dom);
        }
        let _ = launched
            .pipe
            .call(
                "network.removeDataCollector",
                json!({"collector": collector}),
            )
            .await;
        let network_len = network.len();
        let report = json!({
            "bounds": {
                "domDepth": MAX_DOM_DEPTH,
                "maxBodyBytes": MAX_BODY_BYTES,
                "maxOutputBytes": MAX_INSPECT_OUTPUT,
                "maxRequests": MAX_INSPECT_REQUESTS,
                "maxTotalBodyBytes": MAX_TOTAL_BODY_BYTES,
            },
            "context": context,
            "cookies": inspect_cookies(&cookies, include_sensitive),
            "dom": dom,
            "forms": forms,
            "includeSensitive": include_sensitive,
            "localStorage": local_storage,
            "network": network,
            "networkCapture": {
                "eventWindowMs": 5000,
                "requests": network_len,
                "truncated": network_truncated,
            },
            "pipe": true,
            "tcpListeners": launched.child.id().map(tcp_listener_count).unwrap_or_default(),
            "url": redact_url(url, include_sensitive),
        });
        let size = serde_json::to_vec(&report)
            .map_err(|error| format!("encode inspection result: {error}"))?
            .len();
        if size > MAX_INSPECT_OUTPUT {
            return Err(format!(
                "inspection output exceeded {} bytes",
                MAX_INSPECT_OUTPUT
            ));
        }
        Ok(report)
    })
    .await;
    let result = match result {
        Ok(result) => result,
        Err(_) => {
            let error = "inspection timed out after 60 seconds; connection disabled".to_string();
            launched.pipe.disable(error.clone());
            Err(error)
        }
    };
    finish(launched, result).await
}

pub(super) fn compare_screenshot(
    path: &Path,
    pixels: &[u8],
    width: u32,
    height: u32,
) -> Result<Value, String> {
    let metadata =
        fs::metadata(path).map_err(|error| format!("inspect comparison PNG: {error}"))?;
    if metadata.len() > MAX_SCREENSHOT_BYTES as u64 {
        return Err(format!(
            "comparison PNG exceeded {} bytes",
            MAX_SCREENSHOT_BYTES
        ));
    }
    let png = fs::read(path).map_err(|error| format!("read comparison PNG: {error}"))?;
    let image = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
        .map_err(|error| format!("decode comparison PNG: {error}"))?;
    if image.width() != width || image.height() != height {
        return Err("comparison PNG dimensions do not match the screenshot".into());
    }
    let baseline = image.to_rgba8().into_raw();
    let different = pixels
        .chunks_exact(4)
        .zip(baseline.chunks_exact(4))
        .filter(|(actual, expected)| actual != expected)
        .count();
    let total = usize::try_from(width)
        .ok()
        .and_then(|width| {
            usize::try_from(height)
                .ok()
                .and_then(|height| width.checked_mul(height))
        })
        .ok_or_else(|| "screenshot dimensions are too large".to_string())?;
    Ok(json!({
        "baselinePixelSha1": format!("{:x}", Sha1::digest(&baseline)),
        "differentPixels": different,
        "ratio": different as f64 / total as f64,
        "totalPixels": total,
    }))
}

pub(super) fn write_screenshot(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let (mut file, created) =
        match crate::sys::open_no_follow(OpenOptions::new().write(true).create_new(true), path) {
            Ok(file) => (file, true),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (
                crate::sys::open_no_follow(OpenOptions::new().write(true), path)
                    .map_err(|error| format!("open screenshot output: {error}"))?,
                false,
            ),
            Err(error) => return Err(format!("create screenshot output: {error}")),
        };
    if created {
        crate::sys::set_file_private(&file)
            .map_err(|error| format!("secure screenshot output: {error}"))?;
    }
    let metadata = file
        .metadata()
        .map_err(|error| format!("inspect screenshot output: {error}"))?;
    let owned = crate::sys::file_owned_by_me(&file)
        .map_err(|error| format!("inspect screenshot output: {error}"))?;
    if !metadata.is_file()
        || !owned
        || crate::sys::mode(&metadata).is_some_and(|mode| mode != 0o600)
    {
        return Err("screenshot output must be a mode-0600 regular file owned by this user".into());
    }
    file.set_len(0)
        .map_err(|error| format!("truncate screenshot output: {error}"))?;
    file.write_all(bytes)
        .map_err(|error| format!("write screenshot output: {error}"))
}

pub async fn render(
    browser: &Path,
    profile: Option<&Path>,
    url: &str,
    render_mode: RenderMode,
    output: Option<&Path>,
    compare: Option<&Path>,
) -> Result<Value, String> {
    let parsed_url = url::Url::parse(url).map_err(|_| "render URL is invalid".to_string())?;
    if !matches!(parsed_url.scheme(), "http" | "https" | "data") {
        return Err("render URL must use http, https, or data".into());
    }
    let launched = launch(
        browser,
        profile,
        render_mode,
        EngineTransport::Pipe,
        Some((1280, 720)),
        false,
        &crate::net::Config::default(),
    )
    .await?;
    let result = tokio::time::timeout(Duration::from_secs(60), async {
        let context = initialize_session(&launched).await?;
        launched
            .pipe
            .call(
                "browsingContext.setViewport",
                json!({
                    "context": context,
                    "devicePixelRatio": 1,
                    "viewport": {
                        "height": RENDER_VIEWPORT_HEIGHT,
                        "width": RENDER_VIEWPORT_WIDTH,
                    },
                }),
            )
            .await?;
        launched
            .pipe
            .call(
                "browsingContext.navigate",
                json!({"context": context, "url": url, "wait": "complete"}),
            )
            .await?;
        launched
            .pipe
            .call(
                "script.evaluate",
                json!({
                    "awaitPromise": true,
                    "expression": "document.fonts.ready.then(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))))",
                    "resultOwnership": "none",
                    "target": internal_target(&context),
                }),
            )
            .await?;
        let metrics = launched
            .pipe
            .call(
                "script.evaluate",
                json!({
                    "awaitPromise": true,
                    "expression": "(async () => { const canvas = document.createElement('canvas'); let webglCreationError = null; canvas.addEventListener('webglcontextcreationerror', event => webglCreationError = event.statusMessage); const gl = canvas.getContext('webgl2') || canvas.getContext('webgl'); let webgl = null; if (gl) { const debug = gl.getExtension('WEBGL_debug_renderer_info'); webgl = { renderer: debug ? gl.getParameter(debug.UNMASKED_RENDERER_WEBGL) : gl.getParameter(gl.RENDERER), vendor: debug ? gl.getParameter(debug.UNMASKED_VENDOR_WEBGL) : gl.getParameter(gl.VENDOR), version: gl.getParameter(gl.VERSION), shadingLanguageVersion: gl.getParameter(gl.SHADING_LANGUAGE_VERSION) }; } let webgpu = { available: !!navigator.gpu, adapter: null }; if (navigator.gpu) { try { const adapter = await Promise.race([navigator.gpu.requestAdapter(), new Promise(resolve => setTimeout(() => resolve(null), 1000))]); if (adapter) { const info = adapter.info || {}; webgpu.adapter = { architecture: info.architecture || null, description: info.description || null, device: info.device || null, vendor: info.vendor || null }; } } catch {} } return JSON.stringify({ colorDepth: screen.colorDepth, devicePixelRatio, innerHeight, innerWidth, media: { colorGamutP3: matchMedia('(color-gamut: p3)').matches, dark: matchMedia('(prefers-color-scheme: dark)').matches, forcedColors: matchMedia('(forced-colors: active)').matches, hover: matchMedia('(hover: hover)').matches, reducedMotion: matchMedia('(prefers-reduced-motion: reduce)').matches }, outerHeight, outerWidth, pixelDepth: screen.pixelDepth, platform: navigator.platform, screen: { availHeight: screen.availHeight, availWidth: screen.availWidth, height: screen.height, width: screen.width }, ua: navigator.userAgent, webdriver: navigator.webdriver, webgl, webglCreationError, webgpu }); })()",
                    "resultOwnership": "none",
                    "target": internal_target(&context),
                }),
            )
            .await?;
        let metrics: Value = serde_json::from_str(&remote_string(&metrics)?)
            .map_err(|error| format!("parse render metrics: {error}"))?;
        if metrics.get("webgl").is_none_or(Value::is_null) {
            let reason = metrics
                .get("webglCreationError")
                .and_then(Value::as_str)
                .unwrap_or("unknown reason");
            return Err(format!("Firefox WebGL is unavailable: {reason}"));
        }
        let screenshot = launched
            .pipe
            .call(
                "browsingContext.captureScreenshot",
                json!({
                    "context": context,
                    "format": {"type": "image/png"},
                    "origin": "viewport",
                }),
            )
            .await?;
        let encoded = screenshot
            .get("data")
            .and_then(Value::as_str)
            .ok_or_else(|| "captureScreenshot returned no data".to_string())?;
        if encoded.len() > MAX_SCREENSHOT_BYTES * 4 / 3 + 8 {
            return Err(format!(
                "screenshot exceeded {} bytes",
                MAX_SCREENSHOT_BYTES
            ));
        }
        let png = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|_| "captureScreenshot returned invalid base64".to_string())?;
        if png.len() > MAX_SCREENSHOT_BYTES {
            return Err(format!(
                "screenshot exceeded {} bytes",
                MAX_SCREENSHOT_BYTES
            ));
        }
        let image = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .map_err(|error| format!("decode screenshot PNG: {error}"))?;
        let width = image.width();
        let height = image.height();
        let pixels = image.to_rgba8().into_raw();
        if let Some(output) = output {
            write_screenshot(output, &png)?;
        }
        let comparison = match compare {
            Some(path) => compare_screenshot(path, &pixels, width, height)?,
            None => Value::Null,
        };
        let capsule_pid = launched.capsule.as_ref().and_then(RenderCapsule::pid);
        let capsule_tcp_listeners = capsule_pid.map(tcp_listener_count).unwrap_or_default();
        let capsule = launched
            .capsule
            .as_ref()
            .map(RenderCapsule::diagnostics)
            .unwrap_or(Value::Null);
        let mut resources = match launched.cgroup.as_ref() {
            Some(cgroup) => cgroup.snapshot(launched.child.id())?,
            None => json!({"limited": false}),
        };
        if let Some(pid) = capsule_pid {
            let member = resources
                .get("processes")
                .and_then(Value::as_array)
                .map(|processes| processes.contains(&Value::from(pid)))
                .unwrap_or(false);
            resources["capsulePid"] = Value::from(pid);
            resources["capsuleMember"] = Value::Bool(member);
        }
        Ok(json!({
            "capsule": capsule,
            "capsuleTcpListeners": capsule_tcp_listeners,
            "context": context,
            "firefoxGpu": launched.gpu_diagnostics.clone(),
            "metrics": metrics,
            "mode": launched.render_mode.as_str(),
            "pipe": true,
            "resources": resources,
            "windowCalibration": launched.window_calibration.lock().map(|value| value.clone()).unwrap_or_else(|_| json!({"error": "lock poisoned"})),
            "screenshot": {
                "bytes": png.len(),
                "comparison": comparison,
                "height": height,
                "pixelSha1": format!("{:x}", Sha1::digest(&pixels)),
                "pngSha1": format!("{:x}", Sha1::digest(&png)),
                "saved": output.is_some(),
                "width": width,
            },
            "tcpListeners": launched.child.id().map(tcp_listener_count).unwrap_or_default(),
        }))
    })
    .await;
    let result = match result {
        Ok(result) => result,
        Err(_) => {
            let error = "render timed out after 60 seconds; connection disabled".to_string();
            launched.pipe.disable(error.clone());
            Err(error)
        }
    };
    finish(launched, result).await
}

pub async fn probe(
    browser: &Path,
    profile: Option<&Path>,
    url: Option<&str>,
    hold: Duration,
) -> Result<Value, String> {
    let render_mode = RenderMode::from_env()?;
    let launched = launch(
        browser,
        profile,
        render_mode,
        EngineTransport::Pipe,
        None,
        false,
        &crate::net::Config::default(),
    )
    .await?;
    let result = async {
        let status = tokio::time::timeout(
            Duration::from_secs(20),
            launched.pipe.call("session.status", json!({})),
        )
        .await
        .map_err(|_| "timed out waiting for BiDi connection".to_string())??;
        if status.get("ready").and_then(Value::as_bool) != Some(true) {
            return Err(format!("BiDi is not ready: {status}"));
        }
        launched
            .pipe
            .call(
                "session.new",
                json!({"capabilities": {"alwaysMatch": {}}}),
            )
            .await?;
        let tree = launched
            .pipe
            .call("browsingContext.getTree", json!({}))
            .await?;
        let context = tree
            .get("contexts")
            .and_then(Value::as_array)
            .and_then(|contexts| contexts.first())
            .and_then(|context| context.get("context"))
            .and_then(Value::as_str)
            .ok_or_else(|| format!("BiDi returned no browsing context: {tree}"))?;
        let evaluated = launched
            .pipe
            .call(
                "script.evaluate",
                json!({
                    "expression": "({webdriver: navigator.webdriver, ua: navigator.userAgent, platform: navigator.platform})",
                    "target": internal_target(context),
                    "awaitPromise": true,
                    "resultOwnership": "none"
                }),
            )
            .await?;
        let profile_state = match url {
            Some(url) => {
                launched
                    .pipe
                    .call(
                        "browsingContext.navigate",
                        json!({"context": context, "url": url, "wait": "complete"}),
                    )
                    .await?;
                let value = launched
                    .pipe
                    .call(
                        "script.evaluate",
                        json!({
                            "expression": "(() => { const key = 'agentfox.profile.probe'; const previous = Number(localStorage.getItem(key) || 0); const current = previous + 1; localStorage.setItem(key, String(current)); document.cookie = `agentfox_profile_probe=${current}; Max-Age=86400; Path=/; SameSite=Lax`; return {previous, current, cookie: document.cookie}; })()",
                            "target": internal_target(context),
                            "awaitPromise": true,
                            "resultOwnership": "none"
                        }),
                    )
                    .await?;
                object_fields(&value)
            }
            None => Value::Null,
        };
        if !hold.is_zero() {
            tokio::time::sleep(hold).await;
        }
        let resources = match launched.cgroup.as_ref() {
            Some(cgroup) => cgroup.snapshot(launched.child.id())?,
            None => json!({"limited": false}),
        };
        Ok(json!({
            "context": context,
            "identity": object_fields(&evaluated),
            "pipe": true,
            "profile": {
                "path": launched._profile.path,
                "persistent": !launched._profile.ephemeral,
            },
            "profileState": profile_state,
            "resources": resources,
            "tcpListeners": launched.child.id().map(tcp_listener_count).unwrap_or_default(),
        }))
    }
    .await;
    let close_result = launched.close().await;
    match (result, close_result) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), _) => Err(error),
        (Ok(_), Err(error)) => Err(error),
    }
}
