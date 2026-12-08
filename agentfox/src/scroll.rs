//! Website scroll capture with real wheel input, contact sheets, and manifests.
//!
//! Image composition uses the `image` crate + an embedded 5x7 bitmap font
//! (replacing Pillow).

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use image::{ImageBuffer, ImageFormat, Rgb, RgbImage};
use serde_json::{json, Value};

use crate::bidi::secure_output;
use crate::capabilities::json_i64;
use crate::errors::{bad_request, internal, DaemonError};
use crate::font5x7::{glyph_height, glyph_width, FONT5X7};
use crate::page::required_str;

const MAX_CAPTURE_BYTES: usize = 512 * 1024 * 1024;
const MAX_COMPOSE_PIXELS: u64 = 128 * 1024 * 1024;

fn checked_image_dimensions(width: i64, height: i64) -> Result<(u32, u32), DaemonError> {
    let width = u32::try_from(width).map_err(|_| internal("composed image width is too large"))?;
    let height =
        u32::try_from(height).map_err(|_| internal("composed image height is too large"))?;
    if u64::from(width) * u64::from(height) > MAX_COMPOSE_PIXELS {
        return Err(internal("composed image exceeded 128 megapixels"));
    }
    Ok((width, height))
}

fn create_output_directory(path: &Path) -> Result<(), DaemonError> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if crate::sys::is_link(&metadata) || !metadata.is_dir() => {
            return Err(bad_request(format!(
                "capture output directory is not a directory: {}",
                path.display()
            )))
        }
        Ok(_) => return Ok(()),
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            return Err(internal(format!(
                "inspect capture output directory {}: {error}",
                path.display()
            )))
        }
        Err(_) => {}
    }
    std::fs::create_dir_all(path).map_err(|error| {
        internal(format!(
            "create capture output directory {}: {error}",
            path.display()
        ))
    })?;
    crate::sys::set_private_dir(path).map_err(|error| {
        internal(format!(
            "secure capture output directory {}: {error}",
            path.display()
        ))
    })
}

struct ScrollParams {
    path: PathBuf,
    distance: i64,
    steps: usize,
    delay_ms: u64,
    columns: usize,
    frames_per_sheet: usize,
    frame_format: String,
    frame_quality: u8,
    asset_wait_ms: u64,
    tail_frames: usize,
    viewport_width: u32,
    viewport_height: u32,
    preload_assets: bool,
    create_overview: bool,
    direction: String,
    labels: bool,
    keep_frames: bool,
    selector: Option<String>,
    initial_wait_ms: u64,
    sync_viewport: bool,
    reload: bool,
    dismiss_cookie_banners: bool,
    force_reveal_hidden: bool,
    start_top: bool,
    frame_dir: Option<PathBuf>,
    output_dir: Option<String>,
    manifest_path: Option<PathBuf>,
}

fn bounded_int(
    payload: &Value,
    key: &str,
    default: i64,
    minimum: i64,
    maximum: i64,
) -> Result<i64, DaemonError> {
    let value = payload.get(key).cloned().unwrap_or(json!(default));
    let Some(value) = json_i64(&value) else {
        return Err(bad_request(format!("{key} must be an integer")));
    };
    if value < minimum || value > maximum {
        return Err(bad_request(format!(
            "{key} must be between {minimum} and {maximum}"
        )));
    }
    Ok(value)
}

fn parse_params(payload: &Value) -> Result<ScrollParams, DaemonError> {
    let path = PathBuf::from(required_str(payload, "path")?);
    let suffix = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
        .unwrap_or_default();
    if !matches!(suffix.as_str(), "png" | "jpg" | "jpeg") {
        return Err(bad_request("path must end in .png, .jpg, or .jpeg"));
    }
    let mut frame_format = payload
        .get("frame_format")
        .and_then(|v| v.as_str())
        .unwrap_or("jpeg")
        .to_string();
    if frame_format == "jpg" {
        frame_format = "jpeg".into();
    }
    if frame_format != "png" && frame_format != "jpeg" {
        return Err(bad_request("frame_format must be png or jpeg"));
    }
    let direction = payload
        .get("direction")
        .and_then(|v| v.as_str())
        .unwrap_or("down")
        .to_string();
    if direction != "down" && direction != "up" {
        return Err(bad_request("direction must be down or up"));
    }
    let selector = payload
        .get("selector")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let frame_dir = payload
        .get("frame_dir")
        .and_then(|v| v.as_str())
        .map(PathBuf::from);
    let manifest_path = payload
        .get("manifest_path")
        .and_then(|v| v.as_str())
        .map(PathBuf::from);
    let output_dir = payload
        .get("output_dir")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    Ok(ScrollParams {
        path: path.clone(),
        distance: bounded_int(payload, "distance", 80, 1, 100_000)?,
        steps: bounded_int(payload, "steps", 256, 1, 8192)? as usize,
        delay_ms: bounded_int(payload, "delay_ms", 80, 0, 30_000)? as u64,
        columns: bounded_int(payload, "columns", 3, 1, 12)? as usize,
        frames_per_sheet: bounded_int(payload, "frames_per_sheet", 12, 0, 64)? as usize,
        frame_format,
        frame_quality: bounded_int(payload, "frame_quality", 85, 1, 100)? as u8,
        asset_wait_ms: bounded_int(payload, "asset_wait_ms", 500, 0, 60_000)? as u64,
        tail_frames: bounded_int(payload, "tail_frames", 8, 0, 64)? as usize,
        viewport_width: bounded_int(payload, "viewport_width", 1920, 320, 7680)? as u32,
        viewport_height: bounded_int(payload, "viewport_height", 1080, 240, 4320)? as u32,
        preload_assets: payload
            .get("preload_assets")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        create_overview: payload
            .get("overview")
            .and_then(|v| v.as_bool())
            .unwrap_or(true),
        direction,
        labels: payload
            .get("labels")
            .and_then(|v| v.as_bool())
            .unwrap_or(true),
        keep_frames: payload
            .get("keep_frames")
            .and_then(|v| v.as_bool())
            .unwrap_or(true),
        selector,
        initial_wait_ms: bounded_int(payload, "initial_wait_ms", 0, 0, 120_000)? as u64,
        sync_viewport: payload
            .get("sync_viewport")
            .and_then(Value::as_bool)
            .unwrap_or_else(|| {
                payload.get("viewport_width").is_some() || payload.get("viewport_height").is_some()
            }),
        reload: payload
            .get("reload")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        dismiss_cookie_banners: payload
            .get("dismiss_cookie_banners")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        force_reveal_hidden: payload
            .get("force_reveal_hidden")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        start_top: payload
            .get("start_top")
            .and_then(|v| v.as_bool())
            .or_else(|| payload.get("fresh_url_capture").and_then(|v| v.as_bool()))
            .unwrap_or(false),
        frame_dir,
        output_dir,
        manifest_path,
    })
}

#[allow(async_fn_in_trait)]
pub(crate) trait ScrollBackend {
    async fn set_viewport(&mut self, width: u32, height: u32) -> Result<(), DaemonError>;
    async fn restore_viewport(&mut self) -> Result<(), DaemonError>;
    async fn reload(&mut self) -> Result<(), DaemonError>;
    async fn evaluate(
        &mut self,
        expression: &str,
        arg: Option<&Value>,
    ) -> Result<Value, DaemonError>;
    async fn wait_network_idle(&mut self, timeout_ms: u64);
    async fn capture(&mut self, format: &str, quality: u8) -> Result<Vec<u8>, DaemonError>;
    async fn mouse_move(&mut self, x: f64, y: f64) -> Result<(), DaemonError>;
    async fn wheel(&mut self, x: f64, y: f64, delta_y: f64) -> Result<(), DaemonError>;
    async fn current_url(&mut self) -> Result<String, DaemonError>;
    async fn normalize_selector(&mut self, selector: &str) -> Result<String, DaemonError>;
}

// Only the sandbox holds node references and rollback data. Never stamp
// selectors onto inspected elements. Restore original attribute absence as well.
const CAPTURE_STATE: &str = r#"(() => {
  const key = Symbol.for('agentfox.captureState');
  return globalThis[key] ??= (() => {
    const styles = new Map(), scroll = new Map();
    const rememberStyle = el => {
      if (!styles.has(el)) styles.set(el, el.getAttribute('style'));
    };
    const rememberScroll = el => {
      if (el && !scroll.has(el)) scroll.set(el, [el.scrollLeft, el.scrollTop]);
    };
    const rememberChain = el => {
      for (let node = el; node; node = node.parentElement || node.getRootNode().host) {
        if (node.scrollHeight > node.clientHeight || node.scrollWidth > node.clientWidth)
          rememberScroll(node);
      }
    };
    const state = {rememberStyle, rememberScroll, rememberChain, styles, scroll, shell: null};
    state.trackWheel = ([x,y]) => {
      let el = document.elementFromPoint(x,y);
      for (let inner; (inner = el?.shadowRoot?.elementFromPoint(x,y)) && inner !== el;) el = inner;
      if (state.wheelTarget !== el) {
        state.wheelTarget = el;
        rememberChain(el);
      }
    };
    rememberScroll(document.scrollingElement);
    return state;
  })();
})()"#;

async fn capture_eval(
    backend: &mut impl ScrollBackend,
    function: &str,
    arg: Option<&Value>,
) -> Result<Value, DaemonError> {
    let expression =
        format!("arg => {{ const state = {CAPTURE_STATE}; return ({function})(arg); }}");
    backend.evaluate(&expression, arg).await
}

const SCROLL_TO_TOP: &str = r#"selector => {
    const target = (selector && document.querySelector(selector)) || document.scrollingElement;
    if (target) {
      state.rememberScroll(target);
      target.scrollTo({top:0,left:0,behavior:'instant'});
    }
}"#;

const RESTORE_STYLES: &str = r#"() => {
  for (const [el, style] of globalThis[Symbol.for('agentfox.captureState')]?.styles ?? []) {
    if (style === null) el.removeAttribute('style');
    else el.setAttribute('style', style);
  }
}"#;

const RESTORE_SCROLL: &str = r#"() => {
  const key = Symbol.for('agentfox.captureState');
  const state = globalThis[key];
  delete globalThis[key];
  if (!state) return;
  for (const [el, [left, top]] of state.scroll) {
    if (el.isConnected && (el.scrollLeft !== left || el.scrollTop !== top))
      el.scrollTo({left, top, behavior:'instant'});
  }
}"#;

pub(crate) async fn website_scroll_snapshot_with(
    backend: &mut impl ScrollBackend,
    payload: &Value,
    cancelled: impl std::future::Future<Output = ()>,
) -> Result<Value, DaemonError> {
    let params = parse_params(payload)?;
    if params.reload {
        backend.reload().await?;
    }
    let result = tokio::select! {
        biased;
        () = cancelled => Err(DaemonError::new(499, "cancelled", "Scroll capture cancelled")),
        result = capture_packed(backend, &params) => result,
    };
    finish_capture(backend, &params, result).await
}

async fn finish_capture(
    backend: &mut impl ScrollBackend,
    params: &ScrollParams,
    mut result: Result<Value, DaemonError>,
) -> Result<Value, DaemonError> {
    // Every stage is attempted, preserving the primary outcome and code.
    let mut warnings = Vec::new();
    if params.force_reveal_hidden || params.dismiss_cookie_banners {
        if let Err(error) = backend.evaluate(RESTORE_STYLES, None).await {
            warnings.push(json!({"stage":"styles","code":error.code,"message":error.message}));
        }
    }
    if params.sync_viewport {
        if let Err(error) = backend.restore_viewport().await {
            warnings.push(json!({"stage":"viewport","code":error.code,"message":error.message}));
        }
    }
    if let Err(error) = backend.evaluate(RESTORE_SCROLL, None).await {
        warnings.push(json!({"stage":"scroll","code":error.code,"message":error.message}));
    }
    if !warnings.is_empty() {
        match &mut result {
            Ok(value) => value["cleanup_warnings"] = json!(warnings),
            Err(error) => {
                let mut details = error.details.take().unwrap_or(json!({}));
                if !details.is_object() {
                    details = json!({"primary":details});
                }
                details["cleanup_warnings"] = json!(warnings);
                error.details = Some(details);
            }
        }
    }
    result
}

async fn capture_packed(
    backend: &mut impl ScrollBackend,
    params: &ScrollParams,
) -> Result<Value, DaemonError> {
    capture_eval(backend, "() => {}", None).await?;
    // Viewport sync.
    let mut viewport_sync = json!({
        "requested": {"width": params.viewport_width, "height": params.viewport_height},
        "changed": false,
    });
    if params.sync_viewport {
        backend
            .set_viewport(params.viewport_width, params.viewport_height)
            .await?;
        viewport_sync["changed"] = json!(true);
    }

    if params.initial_wait_ms > 0 {
        tokio::time::sleep(Duration::from_millis(params.initial_wait_ms)).await;
    }
    backend
        .wait_network_idle(params.asset_wait_ms.clamp(1_000, 15_000))
        .await;
    let initial_assets = wait_visible_assets(backend, params.asset_wait_ms).await?;
    let cookie_banner = if params.dismiss_cookie_banners {
        hide_cookie_banner(backend).await?
    } else {
        json!({"dismissed": false})
    };

    // Optional force-reveal of hidden app shells above a stuck loader.
    let mut force_reveal: Value = json!({"revealed": false});
    if params.force_reveal_hidden {
        force_reveal = capture_eval(
            backend,
            r#"() => {
              const candidates = Array.from(document.body?.children || []).filter((el) => {
                const style = getComputedStyle(el);
                return style.visibility === 'hidden' && (el.textContent || '').trim().length > 80;
              });
              const shell = candidates.sort((a, b) => (b.textContent || '').length - (a.textContent || '').length)[0];
              if (!shell) return { revealed: false };
              state.shell = shell;
              state.rememberStyle(shell);
              state.rememberScroll(shell);
              const changes = {
                visibility: 'visible', display: 'block', 'pointer-events': 'auto',
                position: 'fixed', inset: '0', 'z-index': '2147483646', overflow: 'hidden'
              };
              for (const [name, value] of Object.entries(changes))
                shell.style.setProperty(name, value, 'important');
              const possibleTargets = [shell, ...shell.querySelectorAll('*')].filter((el) => {
                const style = getComputedStyle(el);
                const overflowY = style.overflowY;
                return el.clientHeight > 0 && el.scrollHeight > el.clientHeight + 2 &&
                  (overflowY === 'auto' || overflowY === 'scroll');
              });
              const target = possibleTargets.sort(
                (a, b) => (b.scrollHeight - b.clientHeight) - (a.scrollHeight - a.clientHeight)
              )[0];
              state.rememberScroll(target);
              const address = el => {
                const parts = [];
                for (let node = el; node; node = node.parentElement) {
                  const parent = node.parentElement;
                  parts.unshift(parent ? ':nth-child(' + (Array.from(parent.children).indexOf(node) + 1) + ')' : ':root');
                }
                return parts.join(' > ');
              };
              return {
                revealed: true,
                textLength: (shell.textContent || '').length,
                targetSelector: target ? address(target) : null,
                targetScrollHeight: target?.scrollHeight || null,
                targetClientHeight: target?.clientHeight || null
              };
            }"#,
            None,
        )
        .await?;
    }

    // Resolve the scroll target selector (refs or force-reveal).
    let mut target_selector: Option<String> = params.selector.clone();
    if target_selector.is_none() {
        if let Some(ts) = force_reveal.get("targetSelector").and_then(|v| v.as_str()) {
            target_selector = Some(ts.to_string());
        }
    }
    let target_selector = match target_selector {
        Some(sel) => Some(backend.normalize_selector(&sel).await?),
        None => None,
    };

    if let Some(selector) = &target_selector {
        capture_eval(
            backend,
            "selector => state.rememberChain(document.querySelector(selector))",
            Some(&json!(selector)),
        )
        .await?;
    }

    // Preload assets (optional wheel preflight).
    let preload_info = if params.preload_assets {
        preload_scroll_assets(backend, target_selector.as_deref(), params.asset_wait_ms).await?
    } else {
        json!({"enabled": false, "positions": 0, "assets": []})
    };

    if params.start_top {
        let arg = json!(target_selector);
        capture_eval(backend, SCROLL_TO_TOP, Some(&arg)).await?;
        wait_scroll_settle(
            backend,
            target_selector.as_deref(),
            params.delay_ms.max(80),
            2000,
            None,
        )
        .await;
    }

    // Output layout.
    if let Some(output_dir) = &params.output_dir {
        create_output_directory(Path::new(output_dir))?;
    }
    let output_path = params.path.clone();
    if let Some(parent) = output_path.parent() {
        create_output_directory(parent)?;
    }
    // Clean stale numbered sheets.
    if let Some(parent) = output_path.parent() {
        if let Some(stem) = output_path.file_stem().and_then(|s| s.to_str()) {
            if let Ok(entries) = std::fs::read_dir(parent) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if let Some(rest) = name.strip_prefix(&format!("{stem}-")) {
                        if rest.len() == 3 && rest.chars().all(|c| c.is_ascii_digit()) {
                            let _ = std::fs::remove_file(entry.path());
                        }
                    }
                }
            }
        }
    }
    let persistent_frame_dir = params.frame_dir.clone().unwrap_or_else(|| {
        output_path.with_file_name(format!(
            "{}-frames",
            output_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("out")
        ))
    });
    let keep_frames = params.keep_frames;
    if keep_frames {
        create_output_directory(&persistent_frame_dir)?;
        for pattern in [
            "frame-[0-9][0-9][0-9][0-9].png",
            "frame-[0-9][0-9][0-9][0-9].jpg",
        ] {
            if let Ok(entries) = std::fs::read_dir(&persistent_frame_dir) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if simple_glob(pattern, &name) {
                        let _ = std::fs::remove_file(entry.path());
                    }
                }
            }
        }
    } else {
        create_output_directory(&persistent_frame_dir)?;
    }

    let started = Instant::now();
    let mut frame_paths: Vec<PathBuf> = Vec::new();
    let mut frame_metadata: Vec<Value> = Vec::new();
    let mut captured_bytes = 0usize;
    let mut stop_reason = "step-limit".to_string();
    let signed_distance = if params.direction == "down" {
        params.distance
    } else {
        -params.distance
    };

    async fn scroll_metrics(
        backend: &mut impl ScrollBackend,
        target: Option<&str>,
    ) -> Result<Value, DaemonError> {
        let arg = json!(target);
        backend
            .evaluate(
                r#"(selector) => {
          const root = document.scrollingElement || document.documentElement;
          const target = selector ? document.querySelector(selector) : null;
          const viewportHeight = window.innerHeight;
          const maxY = Math.max(0, root.scrollHeight - viewportHeight);
          const result = {
            x: window.scrollX, y: window.scrollY,
            viewportWidth: window.innerWidth, viewportHeight,
            scrollWidth: root.scrollWidth, scrollHeight: root.scrollHeight,
            maxY, documentScrollable: maxY > 1
          };
          if (target) {
            result.target = {
              scrollLeft: target.scrollLeft, scrollTop: target.scrollTop,
              scrollWidth: target.scrollWidth, scrollHeight: target.scrollHeight,
              clientWidth: target.clientWidth, clientHeight: target.clientHeight,
              maxY: Math.max(0, target.scrollHeight - target.clientHeight)
            };
          }
          return result;
        }"#,
                Some(&arg),
            )
            .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn capture_frame(
        backend: &mut impl ScrollBackend,
        step_index: usize,
        asset_wait_ms: u64,
        target_selector: Option<&str>,
        force_reveal: &Value,
        frame_format: &str,
        frame_quality: u8,
        frame_dir: &Path,
        signed_distance: i64,
        started: Instant,
        keep_frames: bool,
        captured_bytes: &mut usize,
        frame_paths: &mut Vec<PathBuf>,
        frame_metadata: &mut Vec<Value>,
    ) -> Result<(), DaemonError> {
        let asset_state = wait_visible_assets(backend, asset_wait_ms).await?;
        let mut forced_text_count = 0;
        if force_reveal
            .get("revealed")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            let forced = capture_eval(
                backend,
                r#"() => {
              const shell = state.shell;
              if (!shell) return 0;
              let count = 0;
              for (const el of shell.querySelectorAll('[style]')) {
                const style = getComputedStyle(el);
                const rect = el.getBoundingClientRect();
                if (Number(style.opacity) <= 0.01 && (el.textContent || '').trim() &&
                    rect.bottom > 0 && rect.top < innerHeight && rect.right > 0 && rect.left < innerWidth) {
                  state.rememberStyle(el);
                  el.style.setProperty('opacity', '1', 'important');
                  count += 1;
                }
              }
              return count;
                }"#,
                None,
            )
            .await?;
            forced_text_count = forced.as_i64().unwrap_or(0);
        }
        let suffix = if frame_format == "jpeg" { "jpg" } else { "png" };
        let path = frame_dir.join(format!("frame-{step_index:04}.{suffix}"));
        let bytes = backend.capture(frame_format, frame_quality).await?;
        *captured_bytes = captured_bytes
            .checked_add(bytes.len())
            .ok_or_else(|| internal("capture size overflow"))?;
        if *captured_bytes > MAX_CAPTURE_BYTES {
            return Err(internal("scroll capture exceeded 512 MiB"));
        }
        secure_output(&path, &bytes).map_err(|error| internal(format!("frame write: {error}")))?;
        let mut state = scroll_metrics(backend, target_selector).await?;
        let state_obj = state.as_object_mut().unwrap();
        state_obj.insert("index".into(), json!(step_index));
        state_obj.insert(
            "elapsed_ms".into(),
            json!(started.elapsed().as_millis() as u64),
        );
        state_obj.insert(
            "wheel_delta".into(),
            json!(if step_index == 0 { 0 } else { signed_distance }),
        );
        state_obj.insert(
            "path".into(),
            if keep_frames {
                json!(path.to_string_lossy())
            } else {
                Value::Null
            },
        );
        state_obj.insert(
            "forced_visible_text_elements".into(),
            json!(forced_text_count),
        );
        state_obj.insert("assets".into(), asset_state);
        frame_paths.push(path);
        frame_metadata.push(state);
        Ok(())
    }

    // Frame zero, then the wheel loop.
    let viewport = backend
        .evaluate(
            "() => ({ width: window.innerWidth, height: window.innerHeight })",
            None,
        )
        .await?;
    let (mouse_x, mouse_y) = match &target_selector {
        Some(sel) => {
            let arg = json!(sel);
            let box_value = backend.evaluate("selector => { const el=document.querySelector(selector); if (!el) return null; const r=el.getBoundingClientRect(); return {x:r.x,y:r.y,width:r.width,height:r.height}; }", Some(&arg)).await?;
            let x = box_value.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0)
                + box_value
                    .get("width")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0)
                    / 2.0;
            let y = box_value.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0)
                + box_value
                    .get("height")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0)
                    / 2.0;
            (x, y)
        }
        None => {
            let w = viewport
                .get("width")
                .and_then(|v| v.as_f64())
                .unwrap_or(1.0);
            let h = viewport
                .get("height")
                .and_then(|v| v.as_f64())
                .unwrap_or(1.0);
            (w / 2.0, h / 2.0)
        }
    };
    capture_frame(
        backend,
        0,
        params.asset_wait_ms,
        target_selector.as_deref(),
        &force_reveal,
        &params.frame_format,
        params.frame_quality,
        &persistent_frame_dir,
        signed_distance,
        started,
        keep_frames,
        &mut captured_bytes,
        &mut frame_paths,
        &mut frame_metadata,
    )
    .await?;
    capture_eval(
        backend,
        "wheel => state.trackWheel(wheel)",
        Some(&json!([mouse_x, mouse_y])),
    )
    .await?;
    backend.mouse_move(mouse_x, mouse_y).await?;

    let mut boundary_kind: Option<String> = None;
    let mut boundary_frame_index: Option<usize> = None;
    let total_steps = params.steps + params.tail_frames;
    for step_index in 1..=total_steps {
        if boundary_kind.is_none() && step_index > params.steps {
            break;
        }
        let dy = signed_distance as f64;
        backend.wheel(mouse_x, mouse_y, dy).await?;
        wait_scroll_settle(
            backend,
            target_selector.as_deref(),
            params.delay_ms.max(80),
            (params.delay_ms * 6).max(1000),
            Some((mouse_x, mouse_y)),
        )
        .await;
        capture_frame(
            backend,
            step_index,
            params.asset_wait_ms,
            target_selector.as_deref(),
            &force_reveal,
            &params.frame_format,
            params.frame_quality,
            &persistent_frame_dir,
            signed_distance,
            started,
            keep_frames,
            &mut captured_bytes,
            &mut frame_paths,
            &mut frame_metadata,
        )
        .await?;
        let state = frame_metadata.last().cloned().unwrap_or_default();
        let mut reached_kind: Option<String> = None;
        if let Some(target_state) = state.get("target") {
            let target_max = target_state
                .get("maxY")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            if target_max > 1.0 {
                let target_y = target_state
                    .get("scrollTop")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0);
                if (params.direction == "down" && target_y >= target_max - 1.0)
                    || (params.direction == "up" && target_y <= 1.0)
                {
                    reached_kind = Some("target-scroll-boundary".into());
                }
            }
        } else if state
            .get("documentScrollable")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            let y = state.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let max_y = state.get("maxY").and_then(|v| v.as_f64()).unwrap_or(0.0);
            if (params.direction == "down" && y >= max_y - 1.0)
                || (params.direction == "up" && y <= 1.0)
            {
                reached_kind = Some("document-scroll-boundary".into());
            }
        }
        if let Some(kind) = reached_kind {
            if boundary_kind.is_none() {
                boundary_kind = Some(kind.clone());
                boundary_frame_index = Some(step_index);
                if params.tail_frames == 0 {
                    stop_reason = kind;
                    break;
                }
            } else if let Some(boundary_frame_index) = boundary_frame_index {
                if step_index - boundary_frame_index >= params.tail_frames {
                    stop_reason = format!("{kind}-after-{}-tail-frames", params.tail_frames);
                    break;
                }
            }
        }
    }

    // Asset warnings.
    let failed_media = backend
        .evaluate(
            r#"() => [...document.querySelectorAll('video')]
          .map((video) => ({
            src: video.currentSrc || video.querySelector('source')?.src || video.src || null,
            readyState: video.readyState,
            networkState: video.networkState,
            error: video.error ? { code: video.error.code, message: video.error.message } : null
          }))
          .filter((video) => !(video.networkState === HTMLMediaElement.NETWORK_EMPTY && !video.src))
          .filter((video) => video.readyState < 2 || video.networkState === 3)"#,
            None,
        )
        .await?;
    let pending_asset_frames: Vec<Value> = frame_metadata
        .iter()
        .enumerate()
        .filter(|(_, state)| {
            state
                .get("assets")
                .and_then(|a| a.get("pendingImages").and_then(|v| v.as_i64()))
                .unwrap_or(0)
                > 0
                || state
                    .get("assets")
                    .and_then(|a| a.get("pendingVideos").and_then(|v| v.as_i64()))
                    .unwrap_or(0)
                    > 0
                || state
                    .get("assets")
                    .and_then(|a| a.get("failedImages").and_then(|v| v.as_i64()))
                    .unwrap_or(0)
                    > 0
                || state
                    .get("assets")
                    .and_then(|a| a.get("failedVideos").and_then(|v| v.as_i64()))
                    .unwrap_or(0)
                    > 0
        })
        .map(|(index, state)| state.get("index").cloned().unwrap_or(json!(index)))
        .collect();
    let failed_media_list = failed_media.as_array().cloned().unwrap_or_default();
    let asset_warnings = json!({
        "has_warnings": !pending_asset_frames.is_empty() || !failed_media_list.is_empty(),
        "pending_frame_indices": pending_asset_frames,
        "failed_media": failed_media_list,
    });

    let mut asset_warning_path: Option<PathBuf> = None;
    if let Some(output_dir) = &params.output_dir {
        let warning_path = PathBuf::from(output_dir).join("ASSET-WARNING.txt");
        if asset_warnings
            .get("has_warnings")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            let failed_sources: Vec<String> = failed_media_list
                .iter()
                .filter_map(|m| m.get("src").and_then(|s| s.as_str()).map(|s| s.to_string()))
                .collect();
            let pending: Vec<String> = asset_warnings
                .get("pending_frame_indices")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_i64().map(|i| i.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let mut lines = vec![
                "Some visible media did not finish loading before capture.".to_string(),
                format!(
                    "Frames with unresolved visible media: {} or none",
                    pending.join(", ")
                ),
                "Failed media sources:".to_string(),
            ];
            for source in &failed_sources {
                lines.push(format!("  {source}"));
            }
            lines.push("See manifest.json for machine-readable details.".to_string());
            secure_output(&warning_path, (lines.join("\n") + "\n").as_bytes())
                .map_err(|error| internal(format!("asset warning write: {error}")))?;
            asset_warning_path = Some(warning_path);
        } else {
            let _ = std::fs::remove_file(&warning_path);
        }
    }

    // Contact sheets.
    let effective_frames_per_sheet = if params.frames_per_sheet == 0 {
        if frame_paths.len() > 24 {
            24
        } else {
            frame_paths.len()
        }
    } else {
        params.frames_per_sheet
    };
    let total_sheets = frame_paths.len().div_ceil(effective_frames_per_sheet);
    let mut sheet_paths: Vec<PathBuf> = Vec::new();
    for sheet_index in 0..total_sheets {
        let start = sheet_index * effective_frames_per_sheet;
        let end = (start + effective_frames_per_sheet).min(frame_paths.len());
        let sheet_path = if total_sheets == 1 {
            output_path.clone()
        } else {
            numbered_sheet_path(&output_path, sheet_index + 1)
        };
        tokio::task::spawn_blocking({
            let frames = frame_paths[start..end].to_vec();
            let metadata = frame_metadata[start..end].to_vec();
            let sheet_path = sheet_path.clone();
            let columns = params.columns;
            let labels = params.labels;
            move || compose_contact_sheet(&frames, &metadata, &sheet_path, columns, labels)
        })
        .await
        .map_err(|e| internal(format!("sheet task: {e}")))??;
        sheet_paths.push(sheet_path);
    }

    // Overview image.
    let mut overview_path: Option<PathBuf> = None;
    if params.create_overview {
        let overview = match &params.output_dir {
            Some(dir) => PathBuf::from(dir).join("overview.jpg"),
            None => output_path.with_file_name(format!(
                "{}-overview.jpg",
                output_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("out")
            )),
        };
        tokio::task::spawn_blocking({
            let frames = frame_paths.clone();
            let metadata = frame_metadata.clone();
            let overview = overview.clone();
            move || compose_overview(&frames, &metadata, &overview)
        })
        .await
        .map_err(|e| internal(format!("overview task: {e}")))??;
        overview_path = Some(overview);
    }

    // Manifest.
    let manifest_path = params.manifest_path.clone().unwrap_or_else(|| {
        output_path.with_file_name(format!(
            "{}-manifest.json",
            output_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("out")
        ))
    });
    if let Some(parent) = manifest_path.parent() {
        create_output_directory(parent)?;
    }
    let manifest = json!({
        "url": backend.current_url().await.unwrap_or_default(),
        "requested_path": output_path.to_string_lossy(),
        "output_dir": params.output_dir,
        "sheets": sheet_paths.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>(),
        "overview": overview_path.as_ref().map(|p| p.to_string_lossy().into_owned()),
        "frame_dir": if keep_frames { Some(persistent_frame_dir.to_string_lossy().into_owned()) } else { None },
        "frame_count": frame_metadata.len(),
        "captured_bytes": captured_bytes,
        "frames_per_sheet": effective_frames_per_sheet,
        "distance": signed_distance,
        "delay_ms": params.delay_ms,
        "tail_frames": params.tail_frames,
        "asset_wait_ms": params.asset_wait_ms,
        "frame_format": params.frame_format,
        "frame_quality": if params.frame_format == "jpeg" { Some(params.frame_quality) } else { None },
        "stop_reason": stop_reason,
        "force_reveal": force_reveal,
        "viewport_sync": viewport_sync,
        "page_visible": true,
        "initial_assets": initial_assets,
        "cookie_banner": cookie_banner,
        "preload": preload_info,
        "asset_warnings": asset_warnings,
        "asset_warning_file": asset_warning_path.as_ref().map(|p| p.to_string_lossy().into_owned()),
        "frames": frame_metadata,
    });
    let manifest_text =
        serde_json::to_string_pretty(&manifest).map_err(|e| internal(e.to_string()))?;
    secure_output(&manifest_path, manifest_text.as_bytes())
        .map_err(|error| internal(format!("manifest write: {error}")))?;

    if !keep_frames {
        let _ = std::fs::remove_dir_all(&persistent_frame_dir);
    }

    let frame_count = frame_metadata.len();
    let sheet_count = sheet_paths.len();
    Ok(json!({
        "success": true,
        "path": sheet_paths.first().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
        "paths": sheet_paths.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>(),
        "requested_path": output_path.to_string_lossy(),
        "manifest": manifest_path.to_string_lossy(),
        "overview": overview_path.as_ref().map(|p| p.to_string_lossy().into_owned()),
        "output_dir": params.output_dir,
        "frame_dir": if keep_frames { Some(persistent_frame_dir.to_string_lossy().into_owned()) } else { None },
        "frame_count": frame_count,
        "captured_bytes": captured_bytes,
        "frames_per_sheet": effective_frames_per_sheet,
        "sheet_count": sheet_count,
        "distance": signed_distance,
        "delay_ms": params.delay_ms,
        "tail_frames": params.tail_frames,
        "asset_wait_ms": params.asset_wait_ms,
        "frame_format": params.frame_format,
        "frame_quality": if params.frame_format == "jpeg" { Some(params.frame_quality) } else { None },
        "columns": params.columns.min(effective_frames_per_sheet),
        "stop_reason": stop_reason,
        "force_reveal": force_reveal,
        "viewport_sync": viewport_sync,
        "page_visible": true,
        "initial_assets": initial_assets,
        "cookie_banner": cookie_banner,
        "preload": preload_info,
        "asset_warnings": asset_warnings,
        "asset_warning_file": asset_warning_path.as_ref().map(|p| p.to_string_lossy().into_owned()),
        "frames": frame_metadata,
        "message": format!("Scroll snapshot saved to {sheet_count} sheet(s) ({frame_count} frames)"),
    }))
}

async fn scroll_position(
    backend: &mut impl ScrollBackend,
    selector: Option<&str>,
    wheel: Option<(f64, f64)>,
) -> f64 {
    let arg = json!([selector, wheel]);
    let value = capture_eval(
        backend,
        r#"([selector, wheel]) => {
          if (wheel) state.trackWheel(wheel);
          const target = selector ? document.querySelector(selector) : null;
          return target ? target.scrollTop : window.scrollY;
        }"#,
        Some(&arg),
    )
    .await
    .unwrap_or_else(|_| json!(0.0));
    value.as_f64().unwrap_or(0.0)
}

async fn wait_scroll_settle(
    backend: &mut impl ScrollBackend,
    selector: Option<&str>,
    stable_ms: u64,
    timeout_ms: u64,
    wheel: Option<(f64, f64)>,
) -> f64 {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut last = scroll_position(backend, selector, wheel).await;
    let mut stable_since = Instant::now();
    while Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let current = scroll_position(backend, selector, wheel).await;
        if (current - last).abs() <= 0.5 {
            if stable_since.elapsed().as_millis() as u64 >= stable_ms {
                return current;
            }
        } else {
            last = current;
            stable_since = Instant::now();
        }
    }
    last
}

// Do not click a consent button. The opt-in affects pixels only, not
// site consent state, and the exact original inline style is restored.
async fn hide_cookie_banner(backend: &mut impl ScrollBackend) -> Result<Value, DaemonError> {
    capture_eval(
        backend,
        r#"() => {
          const labels = new Set(['accept all', 'accept cookies', 'allow all', 'agree', 'i agree',
                                  'accept', 'allow cookies', 'got it']);
          for (const el of document.querySelectorAll('button,[role="button"],input[type="button"]')) {
            const label = (el.innerText || el.value || el.getAttribute('aria-label') || '').trim();
            if (!labels.has(label.toLowerCase().replace(/\s+/g, ' '))) continue;
            const banner = el.closest('[role="dialog"],dialog,[id*="cookie" i],[class*="cookie" i]');
            if (!banner || banner === document.body || banner === document.documentElement) continue;
            const style = getComputedStyle(banner);
            const rect = banner.getBoundingClientRect();
            if (style.visibility !== 'visible' || rect.width <= 0 || rect.height <= 0) continue;
            if (style.position !== 'fixed' && style.position !== 'sticky' &&
                (rect.width >= innerWidth && rect.height >= innerHeight)) continue;
            state.rememberStyle(banner);
            banner.style.setProperty('visibility', 'hidden', 'important');
            return {dismissed:false, hidden:true, label, trusted:false};
          }
          return {dismissed:false, hidden:false};
        }"#,
        None,
    ).await
}

async fn wait_visible_assets(
    backend: &mut impl ScrollBackend,
    timeout_ms: u64,
) -> Result<Value, DaemonError> {
    let arg = json!(timeout_ms);
    capture_eval(
        backend,
        r#"async (timeoutMs) => {
          const visible = (el) => {
            const r = el.getBoundingClientRect();
            return r.width > 0 && r.height > 0 && r.bottom > 0 && r.top < innerHeight && r.right > 0 && r.left < innerWidth;
          };
          const images = [...document.images].filter(visible);
          const videos = [...document.querySelectorAll('video')].filter(visible);
          const source = (video) => video.currentSrc || video.src || video.querySelector('source')?.src;
          const activeVideos = videos.filter((video) => video.networkState !== HTMLMediaElement.NETWORK_EMPTY || Boolean(source(video)));
          const failedImages = images.filter((img) => img.complete && img.naturalWidth === 0);
          const failedVideos = activeVideos.filter((video) => video.readyState < 2 && (
            video.error || (video.networkState === 3 && Boolean(source(video)))
          ));
          const pendingImages = images.filter((img) => !img.complete);
          const pendingVideos = activeVideos.filter((video) => video.readyState < 2 && !failedVideos.includes(video));
          const waitImage = (img) => new Promise((resolve) => {
            if (img.complete) return resolve();
            const done = () => resolve();
            img.addEventListener('load', done, { once: true });
            img.addEventListener('error', done, { once: true });
          });
          const waitVideo = (video) => new Promise((resolve) => {
            if (video.readyState >= 2) return resolve();
            const done = () => resolve();
            video.addEventListener('loadeddata', done, { once: true });
            video.addEventListener('error', done, { once: true });
          });
          const work = Promise.allSettled([
            document.fonts?.ready || Promise.resolve(),
            ...pendingImages.map(waitImage),
            ...pendingVideos.map(waitVideo)
          ]);
          if (timeoutMs > 0) {
            await Promise.race([work, new Promise((resolve) => setTimeout(resolve, timeoutMs))]);
          }
          await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
          return {
            visibleImages: images.length,
            loadedImages: images.filter((img) => img.complete && img.naturalWidth > 0).length,
            pendingImages: images.filter((img) => !img.complete).length,
            failedImages: failedImages.length,
            visibleVideos: videos.length,
            readyVideos: activeVideos.filter((video) => video.readyState >= 2).length,
            pendingVideos: activeVideos.filter((video) => video.readyState < 2 && !failedVideos.includes(video)).length,
            failedVideos: failedVideos.length
          };
        }"#,
        Some(&arg),
    )
    .await
}

async fn preload_scroll_assets(
    backend: &mut impl ScrollBackend,
    selector: Option<&str>,
    asset_wait_ms: u64,
) -> Result<Value, DaemonError> {
    let arg = json!(selector);
    let geometry = backend
        .evaluate(
            r#"(selector) => {
          const target = selector ? document.querySelector(selector) : null;
          const root = target || document.scrollingElement || document.documentElement;
          const clientHeight = target ? target.clientHeight : innerHeight;
          return {
            maxY: Math.max(0, root.scrollHeight - clientHeight),
            viewportHeight: clientHeight,
            target: Boolean(target)
          };
        }"#,
            Some(&arg),
        )
        .await?;
    let max_y = geometry.get("maxY").and_then(|v| v.as_i64()).unwrap_or(0);
    if max_y <= 1 {
        return Ok(
            json!({"enabled": true, "positions": 0, "maxY": max_y, "assets": [], "physicalWheel": true}),
        );
    }
    let viewport_height = geometry
        .get("viewportHeight")
        .and_then(|v| v.as_i64())
        .unwrap_or(1)
        .max(1);
    let stride = (700_i64)
        .max(viewport_height * 9 / 10)
        .max((max_y + 23) / 24);
    // Reset to top.
    capture_eval(backend, SCROLL_TO_TOP, Some(&arg)).await?;
    let viewport = backend
        .evaluate("() => ({ width: innerWidth, height: innerHeight })", None)
        .await?;
    let w = viewport
        .get("width")
        .and_then(|v| v.as_f64())
        .unwrap_or(1.0)
        / 2.0;
    let h = viewport
        .get("height")
        .and_then(|v| v.as_f64())
        .unwrap_or(1.0)
        / 2.0;
    backend.mouse_move(w, h).await?;
    let mut asset_states: Vec<Value> = Vec::new();
    let mut positions: Vec<Value> = Vec::new();
    for _ in 0..24 {
        let current = scroll_position(backend, selector, Some((w, h))).await;
        if current >= max_y as f64 - 1.0 {
            break;
        }
        backend
            .wheel(w, h, (stride.min(max_y - current as i64)) as f64)
            .await?;
        let settled = wait_scroll_settle(backend, selector, 180, 3000, Some((w, h))).await;
        positions.push(json!(settled));
        asset_states.push(wait_visible_assets(backend, asset_wait_ms).await?);
        if settled <= current + 0.5 {
            break;
        }
    }
    // Return to top with repeated physical input.
    let mut return_wheels = 0;
    for _ in 0..48 {
        let current = scroll_position(backend, selector, Some((w, h))).await;
        if current <= 1.0 {
            break;
        }
        backend
            .wheel(w, h, -(stride.min(current.max(1.0) as i64)) as f64)
            .await?;
        wait_scroll_settle(backend, selector, 180, 3000, Some((w, h))).await;
        return_wheels += 1;
    }
    let return_y = scroll_position(backend, selector, Some((w, h))).await;
    Ok(json!({
        "enabled": true,
        "positions": positions.len(),
        "scrollPositions": positions,
        "maxY": max_y,
        "stride": stride,
        "physicalWheel": true,
        "returnWheels": return_wheels,
        "returnY": return_y,
        "assets": asset_states,
    }))
}

fn numbered_sheet_path(output_path: &Path, sheet_index: usize) -> PathBuf {
    let stem = output_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("out");
    let ext = output_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("png");
    output_path.with_file_name(format!("{stem}-{sheet_index:03}.{ext}"))
}

fn simple_glob(pattern: &str, name: &str) -> bool {
    // Minimal matcher supporting literal bytes and "[0-9]" digit classes —
    // enough for the stale-frame cleanup patterns.
    let p: Vec<u8> = pattern.as_bytes().to_vec();
    let n: Vec<u8> = name.as_bytes().to_vec();
    let (mut pi, mut ni) = (0usize, 0usize);
    while pi < p.len() && ni < n.len() {
        if p[pi] == b'[' {
            let close = p[pi..].iter().position(|&b| b == b']');
            let Some(close) = close else { return false };
            let inner = &p[pi + 1..pi + close];
            let matched = match inner {
                b"0-9" => n[ni].is_ascii_digit(),
                _ => inner.contains(&n[ni]),
            };
            if !matched {
                return false;
            }
            pi += close + 1;
            ni += 1;
        } else if p[pi] == b'*' {
            // star: match the rest greedily by trying every split
            return glob_star(&p[pi + 1..], &n[ni..]);
        } else if p[pi] == b'?' {
            pi += 1;
            ni += 1;
        } else {
            if p[pi] != n[ni] {
                return false;
            }
            pi += 1;
            ni += 1;
        }
    }
    pi == p.len() && ni == n.len()
}

fn glob_star(pattern: &[u8], name: &[u8]) -> bool {
    if pattern.is_empty() {
        return true;
    }
    for skip in 0..=name.len() {
        if simple_glob(
            &String::from_utf8_lossy(pattern),
            &String::from_utf8_lossy(&name[skip..]),
        ) {
            return true;
        }
    }
    false
}

// ---------------------------------------------------------------------------
// image composition (Pillow replacement)
// ---------------------------------------------------------------------------

fn load_frame(path: &Path) -> Result<image::DynamicImage, DaemonError> {
    image::open(path).map_err(|e| internal(format!("open frame {}: {e}", path.display())))
}

fn draw_text_5x7(img: &mut RgbImage, x: i64, y: i64, text: &str, color: Rgb<u8>) {
    let mut cursor = x;
    for ch in text.chars() {
        let byte = ch as u8;
        if !(32..=126).contains(&byte) {
            cursor += glyph_width(byte) as i64 + 1;
            continue;
        }
        let glyph = &FONT5X7[(byte as usize - 32) * 5..(byte as usize - 32) * 5 + 5];
        for (col, bits) in glyph.iter().copied().enumerate() {
            for row in 0..glyph_height() {
                if bits & (1 << row) != 0 {
                    let px = cursor + col as i64;
                    let py = y + row as i64;
                    if px >= 0 && py >= 0 && (px as u32) < img.width() && (py as u32) < img.height()
                    {
                        img.put_pixel(px as u32, py as u32, color);
                    }
                }
            }
        }
        cursor += 6;
    }
}

fn compose_overview(
    frame_paths: &[PathBuf],
    metadata: &[Value],
    output_path: &Path,
) -> Result<(), DaemonError> {
    if frame_paths.is_empty() {
        return Err(bad_request("No scroll snapshot frames were captured"));
    }
    let columns = 6usize;
    let tile_width = 320u32;
    let label_height = 22i64;
    let gutter = 4i64;
    let first = load_frame(&frame_paths[0])?;
    let aspect = first.height() as f64 / first.width().max(1) as f64;
    let tile_height = (tile_width as f64 * aspect).round().max(1.0) as i64;
    let rows = frame_paths.len().div_ceil(columns);
    let (width, height) = checked_image_dimensions(
        columns as i64 * tile_width as i64 + (columns as i64 + 1) * gutter,
        rows as i64 * (tile_height + label_height) + (rows as i64 + 1) * gutter,
    )?;
    let mut sheet: RgbImage = ImageBuffer::from_pixel(width, height, Rgb([10, 10, 10]));
    for (index, (path, state)) in frame_paths.iter().zip(metadata.iter()).enumerate() {
        let image = load_frame(path)?.to_rgb8();
        let scaled = image::imageops::resize(
            &image,
            tile_width,
            (tile_width as f64 / image.width().max(1) as f64 * image.height() as f64)
                .round()
                .max(1.0) as u32,
            image::imageops::FilterType::Lanczos3,
        );
        let column = index % columns;
        let row = index / columns;
        let x = gutter + column as i64 * (tile_width as i64 + gutter);
        let y = gutter + row as i64 * (tile_height + label_height + gutter);
        let scroll_state = state
            .get("target")
            .filter(|v| v.is_object())
            .unwrap_or(state);
        let scroll_y = scroll_state
            .get("scrollTop")
            .and_then(|v| v.as_f64())
            .or_else(|| scroll_state.get("y").and_then(|v| v.as_f64()))
            .unwrap_or(0.0)
            .round() as i64;
        let label = format!(
            "{:04} · {}px",
            state
                .get("index")
                .and_then(|v| v.as_i64())
                .unwrap_or(index as i64),
            scroll_y
        );
        draw_text_5x7(&mut sheet, x + 4, y + 3, &label, Rgb([240, 240, 240]));
        image::imageops::overlay(&mut sheet, &scaled, x, y + label_height);
    }
    if let Some(parent) = output_path.parent() {
        create_output_directory(parent)?;
    }
    let mut encoded = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(sheet)
        .write_to(&mut encoded, ImageFormat::Jpeg)
        .map_err(|error| internal(format!("overview encode: {error}")))?;
    secure_output(output_path, &encoded.into_inner())
        .map_err(|error| internal(format!("overview save: {error}")))
}

fn compose_contact_sheet(
    frame_paths: &[PathBuf],
    metadata: &[Value],
    output_path: &Path,
    requested_columns: usize,
    labels: bool,
) -> Result<(), DaemonError> {
    if frame_paths.is_empty() {
        return Err(bad_request("No scroll snapshot frames were captured"));
    }
    let images: Vec<RgbImage> = frame_paths
        .iter()
        .map(|p| load_frame(p).map(|img| img.to_rgb8()))
        .collect::<Result<_, _>>()?;
    let frame_width = images.iter().map(|i| i.width()).max().unwrap_or(1);
    let frame_height = images.iter().map(|i| i.height()).max().unwrap_or(1);
    let label_height = if labels {
        (32i64).max((52i64).min(frame_height as i64 / 24))
    } else {
        0
    };
    let gutter = 8i64;
    let columns = requested_columns.min(images.len()).max(1);
    let rows = images.len().div_ceil(columns);
    let (width, height) = checked_image_dimensions(
        columns as i64 * frame_width as i64 + (columns as i64 + 1) * gutter,
        rows as i64 * (frame_height as i64 + label_height) + (rows as i64 + 1) * gutter,
    )?;
    let mut sheet: RgbImage = ImageBuffer::from_pixel(width, height, Rgb([12, 12, 12]));
    for (index, (image, state)) in images.iter().zip(metadata.iter()).enumerate() {
        let column = index % columns;
        let row = index / columns;
        let x = gutter + column as i64 * (frame_width as i64 + gutter);
        let y = gutter + row as i64 * (frame_height as i64 + label_height + gutter);
        if labels {
            let elapsed = state
                .get("elapsed_ms")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0)
                / 1000.0;
            let wheel_delta = state
                .get("wheel_delta")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let target_state = state.get("target").filter(|v| v.is_object());
            let (scroll_label, scroll_y) = match target_state {
                Some(ts) => (
                    "targetY",
                    ts.get("scrollTop")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0)
                        .round() as i64,
                ),
                None => (
                    "scrollY",
                    state
                        .get("y")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0)
                        .round() as i64,
                ),
            };
            let absolute_index = state
                .get("index")
                .and_then(|v| v.as_i64())
                .unwrap_or(index as i64);
            let action = if absolute_index == 0 {
                "initial".to_string()
            } else {
                format!("wheel {wheel_delta:+}px")
            };
            let text = format!("{absolute_index:04}  |  {action}  |  {scroll_label} {scroll_y}px  |  {elapsed:.2}s");
            // label background
            for py in y..y + label_height {
                for px in x..x + frame_width as i64 {
                    if px >= 0 && py >= 0 && px < width as i64 && py < height as i64 {
                        sheet.put_pixel(px as u32, py as u32, Rgb([22, 22, 22]));
                    }
                }
            }
            draw_text_5x7(
                &mut sheet,
                x + 12,
                y + (label_height / 5).max(3),
                &text,
                Rgb([245, 245, 245]),
            );
        }
        let image_y = y + label_height;
        image::imageops::overlay(&mut sheet, image, x, image_y);
    }
    if let Some(parent) = output_path.parent() {
        create_output_directory(parent)?;
    }
    let suffix = output_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    let format = if suffix == "jpg" || suffix == "jpeg" {
        ImageFormat::Jpeg
    } else {
        ImageFormat::Png
    };
    let mut encoded = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(sheet)
        .write_to(&mut encoded, format)
        .map_err(|error| internal(format!("sheet encode: {error}")))?;
    secure_output(output_path, &encoded.into_inner())
        .map_err(|error| internal(format!("sheet save: {error}")))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[derive(Default)]
    struct FailingCleanup {
        calls: Vec<&'static str>,
    }

    impl ScrollBackend for FailingCleanup {
        async fn set_viewport(&mut self, _width: u32, _height: u32) -> Result<(), DaemonError> {
            unreachable!()
        }

        async fn restore_viewport(&mut self) -> Result<(), DaemonError> {
            self.calls.push("viewport");
            Err(internal("viewport restore failed"))
        }

        async fn reload(&mut self) -> Result<(), DaemonError> {
            unreachable!()
        }

        async fn evaluate(
            &mut self,
            expression: &str,
            _arg: Option<&Value>,
        ) -> Result<Value, DaemonError> {
            self.calls.push(match expression {
                RESTORE_STYLES => "styles",
                RESTORE_SCROLL => "scroll",
                _ => unreachable!(),
            });
            Err(internal("script restore failed"))
        }

        async fn wait_network_idle(&mut self, _timeout_ms: u64) {
            unreachable!()
        }

        async fn capture(&mut self, _format: &str, _quality: u8) -> Result<Vec<u8>, DaemonError> {
            unreachable!()
        }

        async fn mouse_move(&mut self, _x: f64, _y: f64) -> Result<(), DaemonError> {
            unreachable!()
        }

        async fn wheel(&mut self, _x: f64, _y: f64, _delta_y: f64) -> Result<(), DaemonError> {
            unreachable!()
        }

        async fn current_url(&mut self) -> Result<String, DaemonError> {
            unreachable!()
        }

        async fn normalize_selector(&mut self, _selector: &str) -> Result<String, DaemonError> {
            unreachable!()
        }
    }

    #[tokio::test]
    async fn cleanup_warnings_never_replace_success_failure_or_cancellation() {
        let params = parse_params(&json!({
            "path":"/tmp/capture.png","force_reveal_hidden":true,"sync_viewport":true
        }))
        .unwrap();
        let mut backend = FailingCleanup::default();
        let success = finish_capture(&mut backend, &params, Ok(json!({"success":true})))
            .await
            .unwrap();
        assert_eq!(success["success"], true);
        assert_eq!(success["cleanup_warnings"].as_array().unwrap().len(), 3);
        assert_eq!(backend.calls, ["styles", "viewport", "scroll"]);

        for (status, code) in [(400, "bad_request"), (499, "cancelled")] {
            let mut backend = FailingCleanup::default();
            let primary = DaemonError::new(status, code, "primary").with_details(json!({"hint":1}));
            let error = finish_capture(&mut backend, &params, Err(primary))
                .await
                .unwrap_err();
            assert_eq!((error.status, error.code.as_str()), (status, code));
            assert_eq!(error.message, "primary");
            let details = error.details.unwrap();
            assert_eq!(details["hint"], 1);
            assert_eq!(details["cleanup_warnings"].as_array().unwrap().len(), 3);
            assert_eq!(backend.calls, ["styles", "viewport", "scroll"]);
        }
    }

    #[test]
    fn explicit_dimensions_opt_into_viewport_sync_unless_disabled() {
        let base = json!({"path":"/tmp/capture.png"});
        assert!(!parse_params(&base).unwrap().sync_viewport);
        let mut custom = base;
        custom["viewport_width"] = json!(800);
        assert!(parse_params(&custom).unwrap().sync_viewport);
        custom["sync_viewport"] = json!(false);
        assert!(!parse_params(&custom).unwrap().sync_viewport);
    }

    #[test]
    fn glob_helpers() {
        assert!(simple_glob(
            "frame-[0-9][0-9][0-9][0-9].png",
            "frame-0001.png"
        ));
        assert!(!simple_glob(
            "frame-[0-9][0-9][0-9][0-9].png",
            "frame-0001.jpg"
        ));
        assert!(!simple_glob(
            "frame-[0-9][0-9][0-9][0-9].png",
            "frame-a001.png"
        ));
    }

    #[test]
    fn numbered_sheet_paths() {
        let path = Path::new("/tmp/out/snapshot.png");
        assert_eq!(
            numbered_sheet_path(path, 1).to_string_lossy(),
            "/tmp/out/snapshot-001.png"
        );
        assert_eq!(
            numbered_sheet_path(path, 12).to_string_lossy(),
            "/tmp/out/snapshot-012.png"
        );
    }

    #[test]
    fn composition_bounds() {
        assert_eq!(checked_image_dimensions(1920, 1080).unwrap(), (1920, 1080));
        assert!(checked_image_dimensions(100_000, 100_000).is_err());
    }

    #[test]
    fn param_validation() {
        let payload = json!({"path": "/tmp/x.png", "distance": 80.0, "steps": 1.0, "delay_ms": 0.0, "columns": 3.0, "frames_per_sheet": 0.0, "frame_quality": 85.0, "asset_wait_ms": 0.0, "tail_frames": 0.0, "viewport_width": 320.0, "viewport_height": 240.0, "initial_wait_ms": 0.0});
        let params = parse_params(&payload).unwrap();
        assert_eq!(params.distance, 80);
        assert_eq!(params.steps, 1);
        assert_eq!(params.columns, 3);
        assert_eq!(
            parse_params(&json!({"path":"/tmp/x.png","initial_wait_ms":120000.0}))
                .unwrap()
                .initial_wait_ms,
            120_000
        );
        assert!(parse_params(&json!({"path":"/tmp/x.png","initial_wait_ms":120001})).is_err());

        let bad = json!({"path": "/tmp/x.txt", "distance": 80});
        assert!(parse_params(&bad).is_err());

        let bad = json!({"path": "/tmp/x.png", "steps": 99999});
        assert!(parse_params(&bad).is_err());

        let bad = json!({"path": "/tmp/x.png", "frame_format": "gif"});
        assert!(parse_params(&bad).is_err());
    }
}
