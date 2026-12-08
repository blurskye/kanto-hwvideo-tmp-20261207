use super::*;

impl ScrollBackend for BrowserState {
    async fn set_viewport(&mut self, width: u32, height: u32) -> Result<(), DaemonError> {
        self.call(
            "browsingContext.setViewport",
            json!({
                "context": self.active_context,
                "viewport": {"width": width, "height": height},
            }),
        )
        .await?;
        for (context, top) in &self.context_top {
            if top == &self.active_context {
                if let Some(page) = self.pages.get_mut(context) {
                    page.viewport = None;
                }
            }
        }
        Ok(())
    }

    async fn restore_viewport(&mut self) -> Result<(), DaemonError> {
        let viewport = self
            .pages
            .get(&self.active_context)
            .and_then(|page| page.viewport_override.as_ref());
        self.call(
            "browsingContext.setViewport",
            json!({"context":self.active_context,"viewport":viewport}),
        )
        .await?;
        for (context, top) in &self.context_top {
            if top == &self.active_context {
                if let Some(page) = self.pages.get_mut(context) {
                    page.viewport = None;
                }
            }
        }
        Ok(())
    }

    async fn reload(&mut self) -> Result<(), DaemonError> {
        let context = self.scope_context().to_string();
        self.call(
            "browsingContext.reload",
            json!({"context": context, "wait": "complete"}),
        )
        .await?;
        if let Some(page) = self.pages.get_mut(&context) {
            page.refs.clear();
            page.viewport = None;
        }
        Ok(())
    }

    async fn evaluate(
        &mut self,
        expression: &str,
        arg: Option<&Value>,
    ) -> Result<Value, DaemonError> {
        let expression = match arg {
            Some(arg) => format!(
                "({expression})({})",
                serde_json::to_string(arg).map_err(|error| internal(error.to_string()))?
            ),
            None => format!("({expression})()"),
        };
        self.eval_value(&expression, true).await
    }

    async fn wait_network_idle(&mut self, timeout_ms: u64) {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        while Instant::now() < deadline {
            if self
                .eval_value("document.readyState", false)
                .await
                .ok()
                .and_then(|value| value.as_str().map(str::to_string))
                .as_deref()
                == Some("complete")
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn capture(&mut self, format: &str, quality: u8) -> Result<Vec<u8>, DaemonError> {
        let mime = if format == "jpeg" {
            "image/jpeg"
        } else {
            "image/png"
        };
        let mut image_format = json!({"type": mime});
        if format == "jpeg" {
            image_format["quality"] = json!(f64::from(quality) / 100.0);
        }
        let result = self
            .call(
                "browsingContext.captureScreenshot",
                json!({
                    "context": self.scope_context(),
                    "format": image_format,
                    "origin": "viewport",
                }),
            )
            .await?;
        let encoded = result
            .get("data")
            .and_then(Value::as_str)
            .ok_or_else(|| internal("captureScreenshot returned no data"))?;
        if encoded.len() > MAX_SCREENSHOT_BYTES * 4 / 3 + 8 {
            return Err(internal("capture frame exceeded 16 MiB"));
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|error| internal(format!("decode capture frame: {error}")))?;
        if bytes.len() > MAX_SCREENSHOT_BYTES {
            return Err(internal("capture frame exceeded 16 MiB"));
        }
        Ok(bytes)
    }

    async fn mouse_move(&mut self, x: f64, y: f64) -> Result<(), DaemonError> {
        self.pointer_action((x.round() as i64, y.round() as i64), "move")
            .await
            .map(|_| ())
    }

    async fn wheel(&mut self, x: f64, y: f64, delta_y: f64) -> Result<(), DaemonError> {
        self.wheel_at(
            (x.round() as i64, y.round() as i64),
            (0, delta_y.round() as i64),
            None,
        )
        .await
    }

    async fn current_url(&mut self) -> Result<String, DaemonError> {
        Ok(self
            .eval_value("location.href", false)
            .await?
            .as_str()
            .unwrap_or_default()
            .to_string())
    }

    async fn normalize_selector(&mut self, selector: &str) -> Result<String, DaemonError> {
        BrowserState::resolve_selector(self, selector)
    }
}
