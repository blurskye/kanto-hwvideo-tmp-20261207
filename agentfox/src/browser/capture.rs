use super::*;

impl BrowserState {
    pub(super) async fn pdf(&self, payload: &Value) -> Result<Value, DaemonError> {
        let path = PathBuf::from(required_str(payload, "path")?);
        if path.extension().and_then(|value| value.to_str()) != Some("pdf") {
            return Err(bad_request("PDF output path must end in .pdf"));
        }
        let mut params = json!({"context": self.scope_context()});
        for key in [
            "background",
            "margin",
            "orientation",
            "page",
            "pageRanges",
            "scale",
            "shrinkToFit",
        ] {
            if let Some(value) = payload.get(key) {
                params[key] = value.clone();
            }
        }
        let result = self.call("browsingContext.print", params).await?;
        let encoded = result
            .get("data")
            .and_then(Value::as_str)
            .ok_or_else(|| internal("browsingContext.print returned no data"))?;
        if encoded.len() > MAX_PDF_BYTES * 4 / 3 + 8 {
            return Err(internal("PDF exceeded 64 MiB"));
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|error| internal(format!("decode PDF: {error}")))?;
        if bytes.len() > MAX_PDF_BYTES {
            return Err(internal("PDF exceeded 64 MiB"));
        }
        secure_output(&path, &bytes).map_err(browser_error)?;
        Ok(json!({
            "success": true,
            "path": path.to_string_lossy(),
            "bytes": bytes.len(),
        }))
    }

    pub(super) async fn set_option(&mut self, payload: &Value) -> Result<Value, DaemonError> {
        let kind = required_str(payload, "kind")?;
        match plan_set(payload)? {
            SetPlan::Viewport => {
                let width = payload
                    .get("width")
                    .and_then(json_i64)
                    .ok_or_else(|| bad_request("width is required"))?;
                let height = payload
                    .get("height")
                    .and_then(json_i64)
                    .ok_or_else(|| bad_request("height is required"))?;
                if !(1..=7680).contains(&width) || !(1..=4320).contains(&height) {
                    return Err(bad_request(
                        "viewport dimensions are outside the supported range",
                    ));
                }
                let mut params = json!({
                    "context": self.active_context,
                    "viewport": {"width": width, "height": height},
                });
                if let Some(scale) = payload.get("scale") {
                    params["devicePixelRatio"] = scale.clone();
                }
                let viewport_override = params["viewport"].clone();
                self.call("browsingContext.setViewport", params).await?;
                self.pages
                    .entry(self.active_context.clone())
                    .or_default()
                    .viewport_override = Some(viewport_override);
                for (context, top) in &self.context_top {
                    if top == &self.active_context {
                        if let Some(page) = self.pages.get_mut(context) {
                            page.viewport = None;
                        }
                    }
                }
            }
            SetPlan::Geolocation => {
                let latitude = payload
                    .get("lat")
                    .and_then(Value::as_f64)
                    .ok_or_else(|| bad_request("lat is required"))?;
                let longitude = payload
                    .get("lng")
                    .and_then(Value::as_f64)
                    .ok_or_else(|| bad_request("lng is required"))?;
                self.call(
                    "emulation.setGeolocationOverride",
                    json!({
                        "contexts": [&self.active_context],
                        "coordinates": {"latitude": latitude, "longitude": longitude},
                    }),
                )
                .await?;
                let origin = self
                    .eval_value("location.origin", false)
                    .await?
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                if origin.starts_with("http://") || origin.starts_with("https://") {
                    self.call(
                        "permissions.setPermission",
                        json!({
                            "descriptor": {"name": "geolocation"},
                            "state": "granted",
                            "origin": origin,
                        }),
                    )
                    .await?;
                }
            }
            SetPlan::Offline => {
                let enabled = payload
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                self.call(
                    "emulation.setNetworkConditions",
                    json!({
                        "contexts": [&self.active_context],
                        "networkConditions": if enabled {
                            json!({"type": "offline"})
                        } else {
                            Value::Null
                        },
                    }),
                )
                .await?;
            }
            SetPlan::Headers => {
                let headers = payload
                    .get("headers")
                    .and_then(Value::as_object)
                    .ok_or_else(|| bad_request("headers must be a string-to-string object"))?;
                if !headers
                    .iter()
                    .all(|(name, value)| !name.is_empty() && value.is_string())
                {
                    return Err(bad_request("headers must be a string-to-string object"));
                }
                let headers: Vec<_> = headers
                    .iter()
                    .map(|(name, value)| {
                        json!({
                            "name": name,
                            "value": {"type": "string", "value": value.as_str().unwrap_or_default()},
                        })
                    })
                    .collect();
                self.call(
                    "network.setExtraHeaders",
                    json!({"contexts": [&self.active_context], "headers": headers}),
                )
                .await?;
            }
        }
        Ok(json!({"success": true, "kind": kind, "standardBiDi": true}))
    }

    pub(super) async fn screenshot(&self, payload: &Value) -> Result<Value, DaemonError> {
        let path = payload
            .get("path")
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join(format!("agentfox-shot-{}.png", uuid4())));
        let format = payload
            .get("format")
            .and_then(Value::as_str)
            .unwrap_or("png");
        let mime = match format {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            _ => return Err(bad_request("screenshot format must be png or jpeg")),
        };
        let mut image_format = json!({"type": mime});
        if mime == "image/jpeg" {
            let quality = payload
                .get("quality")
                .and_then(json_u64)
                .unwrap_or_else(|| canonical_default("screenshot", "quality"));
            if !(1..=canonical_maximum("screenshot", "quality")).contains(&quality) {
                return Err(bad_request("screenshot quality must be between 1 and 100"));
            }
            image_format["quality"] = json!(quality as f64 / 100.0);
        }
        let origin = if payload.get("full").and_then(Value::as_bool) == Some(true) {
            "document"
        } else {
            "viewport"
        };
        let mut params = json!({
            "context": self.scope_context(),
            "format": image_format,
            "origin": origin,
        });
        if let Some(target) = payload.get("selector").and_then(Value::as_str) {
            let shared_id = self.target_shared_id(target).await?;
            params["clip"] = json!({"type":"element","element":{"sharedId":shared_id}});
        }
        let result = self
            .call("browsingContext.captureScreenshot", params)
            .await?;
        let encoded = result
            .get("data")
            .and_then(Value::as_str)
            .ok_or_else(|| internal("captureScreenshot returned no data"))?;
        if encoded.len() > MAX_SCREENSHOT_BYTES * 4 / 3 + 8 {
            return Err(internal("screenshot exceeded 16 MiB"));
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|error| internal(format!("decode screenshot: {error}")))?;
        if bytes.len() > MAX_SCREENSHOT_BYTES {
            return Err(internal("screenshot exceeded 16 MiB"));
        }
        secure_screenshot(&path, &bytes).map_err(browser_error)?;
        Ok(json!({"success": true, "path": path.to_string_lossy()}))
    }
}
