use super::*;

impl BrowserState {
    pub(super) fn journal_top(&self, payload: &Value) -> String {
        payload
            .get("context")
            .and_then(Value::as_str)
            .and_then(|context| {
                self.context_top
                    .get(context)
                    .cloned()
                    .or_else(|| Some(context.to_string()))
            })
            .unwrap_or_else(|| self.active_context.clone())
    }

    pub(super) async fn add_network_collector(&self, top: &str) -> Result<String, DaemonError> {
        let result = self
            .call(
                "network.addDataCollector",
                json!({
                    "collectorType": "blob",
                    "contexts": [top],
                    "dataTypes": ["request", "response"],
                    "maxEncodedDataSize": MAX_NETWORK_COLLECTOR_BYTES,
                }),
            )
            .await?;
        result
            .get("collector")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| internal("network.addDataCollector returned no collector"))
    }

    pub(super) fn fail_unknown_download_start<T>(
        &mut self,
        top: &str,
        directory: PathBuf,
        message: &str,
    ) -> Result<T, DaemonError> {
        self.downloads.insert(
            top.into(),
            DownloadCapture {
                subscription: None,
                unknown_subscription: true,
                behavior: true,
                journal: false,
                directory,
                poisoned: Some(message.into()),
            },
        );
        self.fail_lifecycle(internal(message))
    }

    pub(super) fn fail_unknown_network_component<T>(
        &mut self,
        top: &str,
        subscription: Option<String>,
        unknown_subscription: bool,
        unknown_collector: bool,
        max_body_bytes: usize,
        message: &str,
    ) -> Result<T, DaemonError> {
        self.browser()?.stop_network_journal(top);
        self.network.insert(
            top.into(),
            NetworkCapture {
                subscription,
                unknown_subscription,
                collector: None,
                unknown_collector,
                streams: false,
                journal: false,
                poisoned: Some(message.into()),
                max_body_bytes,
                retained_bodies: HashMap::new(),
                retained_body_order: VecDeque::new(),
                retained_body_bytes: 0,
                bodies_dropped: 0,
            },
        );
        self.fail_lifecycle(internal(message))
    }

    pub(super) fn fail_unknown_console_start<T>(
        &mut self,
        top: &str,
        message: &str,
    ) -> Result<T, DaemonError> {
        self.browser()?.stop_console_journal(top);
        self.console.insert(
            top.into(),
            ConsoleCapture {
                subscription: None,
                unknown_subscription: true,
                worker: false,
                journal: false,
                poisoned: Some(message.into()),
            },
        );
        self.fail_lifecycle(internal(message))
    }

    pub(super) async fn cleanup_download_start(
        &mut self,
        top: &str,
        directory: PathBuf,
        subscription: Option<String>,
        cause: DaemonError,
    ) -> Result<Value, DaemonError> {
        let mut subscription = subscription;
        let mut behavior = true;
        let mut failures = Vec::new();
        if let Some(id) = subscription.as_deref() {
            if let Err(error) = self
                .call("session.unsubscribe", json!({"subscriptions":[id]}))
                .await
            {
                failures.push(format!("download unsubscribe failed: {}", error.message));
            } else {
                subscription = None;
            }
        }
        if let Err(error) = self
            .call(
                "browser.setDownloadBehavior",
                json!({"downloadBehavior":null}),
            )
            .await
        {
            failures.push(format!(
                "download behavior rollback failed: {}",
                error.message
            ));
        } else {
            behavior = false;
        }
        self.browser()?.stop_download_journal(top);
        if failures.is_empty() {
            return Err(cause);
        }
        let message = format!("{}; {}", cause.message, failures.join("; "));
        self.downloads.insert(
            top.into(),
            DownloadCapture {
                subscription,
                unknown_subscription: false,
                behavior,
                journal: false,
                directory,
                poisoned: Some(message.clone()),
            },
        );
        self.fail_lifecycle(internal(message))
    }

    pub(super) async fn cleanup_network_start(
        &mut self,
        top: &str,
        subscription: String,
        collector: Option<String>,
        streams: bool,
        max_body_bytes: usize,
        cause: DaemonError,
    ) -> Result<Value, DaemonError> {
        let mut subscription = Some(subscription);
        let mut collector = collector;
        let mut streams = streams;
        let mut failures = Vec::new();
        if streams {
            if let Err(error) = self
                .call(
                    "agentfox:browser.webSocketHistoryStop",
                    json!({"context":top}),
                )
                .await
            {
                failures.push(format!("network stream rollback failed: {}", error.message));
            } else {
                streams = false;
            }
        }
        if let Some(id) = collector.as_deref() {
            if let Err(error) = self
                .call("network.removeDataCollector", json!({"collector":id}))
                .await
            {
                failures.push(format!(
                    "network collector rollback failed: {}",
                    error.message
                ));
            } else {
                collector = None;
            }
        }
        if let Some(id) = subscription.as_deref() {
            if let Err(error) = self
                .call("session.unsubscribe", json!({"subscriptions":[id]}))
                .await
            {
                failures.push(format!("network unsubscribe failed: {}", error.message));
            } else {
                subscription = None;
            }
        }
        self.browser()?.stop_network_journal(top);
        if failures.is_empty() {
            return Err(cause);
        }
        let message = format!("{}; {}", cause.message, failures.join("; "));
        self.network.insert(
            top.into(),
            NetworkCapture {
                subscription,
                unknown_subscription: false,
                collector,
                unknown_collector: false,
                streams,
                journal: false,
                poisoned: Some(message.clone()),
                max_body_bytes,
                retained_bodies: HashMap::new(),
                retained_body_order: VecDeque::new(),
                retained_body_bytes: 0,
                bodies_dropped: 0,
            },
        );
        self.fail_lifecycle(internal(message))
    }

    pub(super) async fn cleanup_console_start(
        &mut self,
        top: &str,
        subscription: String,
        worker: bool,
        cause: DaemonError,
    ) -> Result<Value, DaemonError> {
        let mut subscription = Some(subscription);
        let mut worker = worker;
        let mut failures = Vec::new();
        if worker {
            if let Err(error) = self
                .call(
                    "agentfox:browser.workerConsoleStop",
                    json!({"contexts":[top]}),
                )
                .await
            {
                failures.push(format!("worker console rollback failed: {}", error.message));
            } else {
                worker = false;
            }
        }
        if let Some(id) = subscription.as_deref() {
            if let Err(error) = self
                .call("session.unsubscribe", json!({"subscriptions":[id]}))
                .await
            {
                failures.push(format!("console unsubscribe failed: {}", error.message));
            } else {
                subscription = None;
            }
        }
        self.browser()?.stop_console_journal(top);
        if failures.is_empty() {
            return Err(cause);
        }
        let message = format!("{}; {}", cause.message, failures.join("; "));
        self.console.insert(
            top.into(),
            ConsoleCapture {
                subscription,
                unknown_subscription: false,
                worker,
                journal: false,
                poisoned: Some(message.clone()),
            },
        );
        self.fail_lifecycle(internal(message))
    }

    pub(super) async fn network_control(
        &self,
        action: &str,
        top: &str,
        payload: &Value,
    ) -> Result<Value, DaemonError> {
        ensure_json_limit(payload, 2 * 1024 * 1024, "network control")?;
        let value = match action {
            "intercept" => {
                let phases = payload
                    .get("phases")
                    .cloned()
                    .unwrap_or_else(|| canonical_array_default("network", payload, "phases"));
                let patterns = payload
                    .get("url_patterns")
                    .cloned()
                    .unwrap_or_else(|| json!([]));
                self.call(
                    "network.addIntercept",
                    json!({"contexts":[top],"phases":phases,"urlPatterns":patterns}),
                )
                .await?
            }
            "remove-intercept" => {
                self.call(
                    "network.removeIntercept",
                    json!({"intercept":required_str(payload,"intercept")?}),
                )
                .await?
            }
            "continue" | "continue-response" | "respond" => {
                let mut params = json!({"request":required_str(payload,"request")?});
                for (source, target) in [
                    ("method", "method"),
                    ("url", "url"),
                    ("reason_phrase", "reasonPhrase"),
                ] {
                    if let Some(value) = payload.get(source) {
                        params[target] = value.clone();
                    }
                }
                if let Some(status) = payload.get("status_code") {
                    params["statusCode"] = status.clone();
                }
                if let Some(body) = payload.get("body") {
                    params["body"] = if let Some(text) = body.as_str() {
                        json!({"type":"string","value":text})
                    } else {
                        body.clone()
                    };
                }
                if let Some(headers) = payload.get("headers") {
                    params["headers"] = network_headers(headers)?;
                }
                let method = match action {
                    "continue" => "network.continueRequest",
                    "continue-response" => "network.continueResponse",
                    _ => "network.provideResponse",
                };
                self.call(method, params).await?
            }
            "fail" => {
                self.call(
                    "network.failRequest",
                    json!({"request":required_str(payload,"request")?}),
                )
                .await?
            }
            "auth" => {
                let auth_action = payload
                    .get("auth_action")
                    .and_then(Value::as_str)
                    .unwrap_or("provideCredentials");
                let mut params =
                    json!({"request":required_str(payload,"request")?,"action":auth_action});
                if auth_action == "provideCredentials" {
                    params["credentials"] = json!({"type":"password","username":required_str(payload,"username")?,"password":required_str(payload,"password")?});
                }
                self.call("network.continueWithAuth", params).await?
            }
            "cache" => {
                let behavior = payload
                    .get("behavior")
                    .and_then(Value::as_str)
                    .unwrap_or("default");
                self.call(
                    "network.setCacheBehavior",
                    json!({"cacheBehavior":behavior,"contexts":[top]}),
                )
                .await?
            }
            _ => unreachable!(),
        };
        Ok(
            json!({"success":true,"action":action,"topContext":top,"value":value,"mutation":true,"trustedInput":false,"standardBiDi":true}),
        )
    }

    pub(super) async fn browser_http_send(
        &mut self,
        top: &str,
        payload: &Value,
        replayed_from: Option<&str>,
    ) -> Result<Value, DaemonError> {
        let url = required_str(payload, "url")?;
        let parsed = Url::parse(&url).map_err(|_| bad_request("HTTP URL must be absolute"))?;
        if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
            return Err(bad_request("HTTP URL must use http or https"));
        }
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(bad_request("HTTP URL credentials are not accepted"));
        }
        let method = payload
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("GET")
            .to_ascii_uppercase();
        if method.is_empty()
            || method.len() > 32
            || !method
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte == b'-')
        {
            return Err(bad_request("HTTP method is invalid"));
        }
        let kind = payload
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("rest");
        if !matches!(kind, "rest" | "graphql" | "json-rpc" | "raw" | "grpc-web") {
            return Err(bad_request(
                "HTTP kind must be rest, graphql, json-rpc, raw, or grpc-web",
            ));
        }
        let mut headers = payload
            .get("headers")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        if headers.len() > 128
            || headers.iter().any(|(name, value)| {
                name.is_empty()
                    || name.len() > 256
                    || !value.is_string()
                    || value.as_str().is_some_and(|value| value.len() > 64 * 1024)
            })
        {
            return Err(bad_request(
                "HTTP headers exceed their count or byte bounds",
            ));
        }
        if kind == "grpc-web" {
            headers
                .entry("content-type")
                .or_insert_with(|| json!("application/grpc-web+proto"));
            headers.entry("x-grpc-web").or_insert_with(|| json!("1"));
        } else if matches!(kind, "graphql" | "json-rpc") {
            headers
                .entry("content-type")
                .or_insert_with(|| json!("application/json"));
        }
        let body_fields = ["body", "base64", "json"]
            .into_iter()
            .filter(|key| payload.get(*key).is_some())
            .count();
        if body_fields > 1 {
            return Err(bad_request(
                "HTTP request accepts only one of body, base64, or json",
            ));
        }
        let body_text = if let Some(value) = payload.get("body") {
            Some(
                value
                    .as_str()
                    .ok_or_else(|| bad_request("HTTP-send body must be a string"))?
                    .to_string(),
            )
        } else if let Some(value) = payload.get("json") {
            Some(
                serde_json::to_string(value)
                    .map_err(|error| bad_request(format!("encode HTTP JSON body: {error}")))?,
            )
        } else {
            None
        };
        let body_base64 = payload
            .get("base64")
            .and_then(Value::as_str)
            .map(str::to_string);
        if body_text
            .as_ref()
            .is_some_and(|value| value.len() > network_body_limit())
        {
            return Err(bad_request("HTTP request body exceeds 1 MiB"));
        }
        if let Some(encoded) = &body_base64 {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .map_err(|_| bad_request("HTTP base64 body is invalid"))?;
            if bytes.len() > network_body_limit() {
                return Err(bad_request("HTTP request body exceeds 1 MiB"));
            }
        }
        let credentials = payload
            .get("credentials")
            .and_then(Value::as_str)
            .unwrap_or("same-origin");
        if !matches!(credentials, "omit" | "same-origin" | "include") {
            return Err(bad_request("HTTP credentials mode is invalid"));
        }
        let redirect = payload
            .get("redirect")
            .and_then(Value::as_str)
            .unwrap_or("follow");
        if !matches!(redirect, "follow" | "error" | "manual") {
            return Err(bad_request("HTTP redirect mode is invalid"));
        }
        let cache = payload
            .get("cache")
            .and_then(Value::as_str)
            .unwrap_or("default");
        if !matches!(
            cache,
            "default" | "no-store" | "reload" | "no-cache" | "force-cache" | "only-if-cached"
        ) {
            return Err(bad_request("HTTP cache mode is invalid"));
        }
        let timeout_ms = payload
            .get("timeout_ms")
            .and_then(json_u64)
            .unwrap_or_else(|| canonical_default("network", "timeout_ms"))
            .clamp(100, canonical_maximum("network", "timeout_ms"));
        let max_response_bytes = payload
            .get("max_response_bytes")
            .and_then(json_u64)
            .unwrap_or_else(|| canonical_default("network", "max_response_bytes"))
            .clamp(1, canonical_maximum("network", "max_response_bytes"))
            as usize;
        let context = payload
            .get("context")
            .and_then(Value::as_str)
            .unwrap_or(top);
        if self.context_top.get(context) != Some(&self.active_context) {
            return Err(bad_request("HTTP context is outside the active tab"));
        }
        let mut start_delay_ms = 0u64;
        let mut throughput_bytes_per_second = 0u64;
        let mut deterministic_loss = false;
        let mut shaping = Value::Null;
        if let Some(shape) = self.network_shaping.get_mut(top) {
            shape.sequence = shape.sequence.saturating_add(1);
            let mut random = shape.seed ^ shape.sequence.wrapping_mul(0x9e37_79b9_7f4a_7c15);
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            let jitter = if shape.jitter_ms == 0 {
                0i64
            } else {
                (random % (shape.jitter_ms.saturating_mul(2).saturating_add(1))) as i64
                    - shape.jitter_ms as i64
            };
            start_delay_ms = (shape.latency_ms as i64 + jitter).max(0) as u64;
            throughput_bytes_per_second = shape.throughput_bytes_per_second;
            deterministic_loss = (random.rotate_left(23) % 10_000) < shape.loss_basis_points as u64;
            shaping = json!({
                "active":true,
                "scope":"agentfox-browser-context-http",
                "sequence":shape.sequence,
                "startDelayMs":start_delay_ms,
                "throughputBytesPerSecond":throughput_bytes_per_second,
                "lossBasisPoints":shape.loss_basis_points,
                "packetLevel":false,
            });
        }
        if deterministic_loss {
            return Ok(json!({
                "success":false,
                "action":if replayed_from.is_some() {"http-replay"} else {"http-send"},
                "browserContext":context,
                "classification":kind,
                "grpcWebSemanticDecoding":false,
                "mutation":true,
                "provenance":"agentfox-channel-shaping",
                "replayedFrom":replayed_from,
                "response":{"fetchError":{"name":"AgentFoxDeterministicLoss","message":"request dropped before network by opt-in channel shaping"}},
                "shaping":shaping,
                "synthetic":false,
                "trustedInput":false,
            }));
        }
        let options = json!({
            "bodyBase64":body_base64,
            "bodyText":body_text,
            "cache":cache,
            "credentials":credentials,
            "headers":headers,
            "maxResponseBytes":max_response_bytes,
            "method":method,
            "redirect":redirect,
            "startDelayMs":start_delay_ms,
            "throughputBytesPerSecond":throughput_bytes_per_second,
            "timeoutMs":timeout_ms,
            "url":url,
        });
        let response = self
            .call(
                "script.callFunction",
                json!({
                    "functionDeclaration":BROWSER_HTTP_FUNCTION,
                    "arguments":[json_to_bidi_local(&options)],
                    "target":internal_target(context),
                    "awaitPromise":true,
                    "resultOwnership":"none",
                }),
            )
            .await?;
        let mut value = script_result(response)?;
        let include_sensitive = payload
            .get("include_sensitive")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if let Some(object) = value.as_object_mut() {
            if let Some(final_url) = object.get("url").and_then(Value::as_str) {
                object.insert(
                    "url".into(),
                    json!(redact_journal_url(final_url, include_sensitive)),
                );
            }
            if let Some(response_headers) = object.get_mut("headers").and_then(Value::as_array_mut)
            {
                if !include_sensitive {
                    for header in response_headers.iter_mut().filter_map(Value::as_object_mut) {
                        header.insert("value".into(), json!("<redacted>"));
                    }
                }
            }
            if let Some(body) = object.get_mut("body").and_then(Value::as_object_mut) {
                if include_sensitive {
                    if payload
                        .get("decode_response")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                    {
                        if let Some(encoded) = body.get("base64").and_then(Value::as_str) {
                            if let Ok(bytes) =
                                base64::engine::general_purpose::STANDARD.decode(encoded)
                            {
                                body.insert("text".into(), json!(String::from_utf8_lossy(&bytes)));
                            }
                        }
                    }
                } else if body.contains_key("base64") {
                    body.insert("base64".into(), json!("<redacted>"));
                }
            }
        }
        ensure_json_limit(&value, MAX_DEEP_INSPECT_BYTES, "HTTP result")?;
        Ok(json!({
            "success":value.get("fetchError").is_none(),
            "action":if replayed_from.is_some() {"http-replay"} else {"http-send"},
            "browserContext":context,
            "classification":kind,
            "grpcWebSemanticDecoding":false,
            "mutation":true,
            "provenance":if replayed_from.is_some() {"agentfox-http-replay"} else {"agentfox-http-send"},
            "replayedFrom":replayed_from,
            "response":value,
            "shaping":shaping,
            "synthetic":false,
            "trustedInput":false,
            "bounds":{"maxRequestBytes":network_body_limit(),"maxResponseBytes":max_response_bytes,"timeoutMs":timeout_ms},
        }))
    }

    pub(super) async fn network_command(&mut self, payload: &Value) -> Result<Value, DaemonError> {
        const EVENTS: [&str; 8] = [
            "agentfox:browser.eventSourceEvent",
            "agentfox:browser.webSocketEvent",
            "network.beforeRequestSent",
            "network.responseStarted",
            "network.responseCompleted",
            "network.authRequired",
            "network.fetchError",
            "browsingContext.contextCreated",
        ];
        let action = payload
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("status");
        let top = self.journal_top(payload);
        if action == "shape" {
            let mode = payload
                .get("mode")
                .and_then(Value::as_str)
                .unwrap_or("status");
            if mode == "stop" {
                let removed = self.network_shaping.remove(&top).is_some();
                return Ok(json!({
                    "success":true,"action":"shape","mode":"stop","active":false,
                    "removed":removed,"scope":"agentfox-browser-context-http",
                    "packetLevel":false,"mutation":true,"trustedInput":false,
                }));
            }
            if mode == "start" {
                let latency_ms = payload.get("latency_ms").and_then(json_u64).unwrap_or(0);
                let jitter_ms = payload.get("jitter_ms").and_then(json_u64).unwrap_or(0);
                let throughput = payload
                    .get("throughput_bytes_per_second")
                    .and_then(json_u64)
                    .unwrap_or(0);
                let loss_percent = payload
                    .get("loss_percent")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                if latency_ms > 60_000
                    || jitter_ms > 60_000
                    || (throughput != 0 && !(1_024..=1_000_000_000).contains(&throughput))
                    || !loss_percent.is_finite()
                    || !(0.0..=100.0).contains(&loss_percent)
                {
                    return Err(bad_request("network shaping values exceed their bounds"));
                }
                self.network_shaping.insert(
                    top.clone(),
                    NetworkShape {
                        latency_ms,
                        jitter_ms,
                        throughput_bytes_per_second: throughput,
                        loss_basis_points: (loss_percent * 100.0).round() as u32,
                        seed: payload.get("seed").and_then(json_u64).unwrap_or(1),
                        sequence: 0,
                    },
                );
            } else if mode != "status" {
                return Err(bad_request(
                    "network shape mode must be start, status, or stop",
                ));
            }
            let state = self.network_shaping.get(&top);
            return Ok(json!({
                "success":true,"action":"shape","mode":mode,"active":state.is_some(),
                "scope":"agentfox-browser-context-http","packetLevel":false,
                "appliesTo":{"httpSend":true,"httpReplay":true,"pageTraffic":false,"dns":false,"tls":false,"webSocket":false,"eventSource":false},
                "latencyMs":state.map(|value|value.latency_ms),
                "jitterMs":state.map(|value|value.jitter_ms),
                "throughputBytesPerSecond":state.map(|value|value.throughput_bytes_per_second),
                "lossBasisPoints":state.map(|value|value.loss_basis_points),
                "sequence":state.map(|value|value.sequence),
                "bounds":{"maxLatencyMs":60_000,"maxJitterMs":60_000,"throughputBytesPerSecond":[1_024,1_000_000_000],"lossPercent":[0,100]},
                "mutation":mode=="start","trustedInput":false,
            }));
        }
        if action == "http-send" {
            return self.browser_http_send(&top, payload, None).await;
        }
        if action == "http-replay" {
            let request_id = required_str(payload, "request")?;
            let (_, _, _, events) = self.browser()?.network_journal_snapshot(&top);
            let request = events
                .iter()
                .find_map(|event| {
                    let params = event.get("params")?;
                    let request = params.get("request")?;
                    (request.get("request").and_then(Value::as_str) == Some(request_id.as_str()))
                        .then_some(request)
                })
                .ok_or_else(|| not_found("HTTP replay request is not retained"))?;
            let mut replay = payload.as_object().cloned().unwrap_or_default();
            replay.insert(
                "url".into(),
                request
                    .get("url")
                    .cloned()
                    .ok_or_else(|| not_found("retained request has no URL"))?,
            );
            replay.insert(
                "method".into(),
                request
                    .get("method")
                    .cloned()
                    .unwrap_or_else(|| json!("GET")),
            );
            if payload
                .get("replay_headers")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                let allow_sensitive = payload
                    .get("allow_sensitive_headers")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                    && payload
                        .get("include_sensitive")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                let mut headers = Map::new();
                for header in request
                    .get("headers")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let Some(name) = header.get("name").and_then(Value::as_str) else {
                        continue;
                    };
                    let lower = name.to_ascii_lowercase();
                    if matches!(
                        lower.as_str(),
                        "host" | "content-length" | "connection" | "origin" | "referer"
                    ) || lower.starts_with("sec-")
                        || (!allow_sensitive
                            && matches!(
                                lower.as_str(),
                                "authorization"
                                    | "proxy-authorization"
                                    | "cookie"
                                    | "set-cookie"
                                    | "x-api-key"
                            ))
                    {
                        continue;
                    }
                    let Some(encoded) = header.get("value") else {
                        continue;
                    };
                    let kind = encoded
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or("string");
                    let raw = encoded
                        .get("value")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let value = if kind == "base64" {
                        base64::engine::general_purpose::STANDARD
                            .decode(raw)
                            .ok()
                            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                    } else {
                        Some(raw.to_string())
                    };
                    if let Some(value) = value {
                        headers.insert(name.to_string(), json!(value));
                    }
                }
                replay.insert("headers".into(), Value::Object(headers));
            }
            if payload
                .get("replay_body")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                if let Some(bodies) = self
                    .network
                    .get(&top)
                    .and_then(|capture| capture.retained_bodies.get(&request_id))
                {
                    let kind = bodies
                        .pointer("/metadata/request/encoding")
                        .and_then(Value::as_str)
                        .unwrap_or("string");
                    if let Some(value) = bodies.get("request").and_then(Value::as_str) {
                        replay.insert(
                            if kind == "base64" { "base64" } else { "body" }.into(),
                            json!(value),
                        );
                    }
                }
            }
            let replay = Value::Object(replay);
            return self
                .browser_http_send(&top, &replay, Some(&request_id))
                .await;
        }
        if matches!(action, "websocket-send" | "websocket-inject") {
            let text = payload.get("text").and_then(Value::as_str);
            let encoded = payload.get("base64").and_then(Value::as_str);
            if text.is_some() == encoded.is_some() {
                return Err(bad_request("exactly one of text or base64 is required"));
            }
            if text.is_some_and(|value| value.len() > network_stream_limit())
                || encoded.is_some_and(|value| value.len() > 2 * network_stream_limit())
            {
                return Err(bad_request("WebSocket payload is limited to 1 MiB"));
            }
            let injected = action == "websocket-inject";
            let socket = payload.get("socket").and_then(Value::as_str);
            let (method, mut params) = if let Some(socket) = socket {
                let requested_context = payload.get("source_context").and_then(Value::as_str);
                let (_, _, _, events) = self.browser()?.network_journal_snapshot(&top);
                let retained = normalize_websocket_events(&events, true)
                    .into_iter()
                    .any(|entry| entry.get("socket").and_then(Value::as_str) == Some(socket));
                if !retained {
                    return Err(not_found("WebSocket ID is not retained for this context"));
                }
                let source_context = requested_context.unwrap_or(&top);
                (
                    "agentfox:browser.webSocketControl",
                    json!({"context":source_context,"socket":socket,"action":if injected {"inject"} else {"send"}}),
                )
            } else {
                let serial = payload
                    .get("serial")
                    .and_then(json_u64)
                    .filter(|value| *value > 0 && *value <= u32::MAX as u64)
                    .ok_or_else(|| bad_request("socket (preferred) or serial is required"))?;
                (
                    if injected {
                        "agentfox:browser.webSocketInject"
                    } else {
                        "agentfox:browser.webSocketSend"
                    },
                    json!({"context":top,"serial":serial}),
                )
            };
            if let Some(text) = text {
                params["text"] = json!(text);
            }
            if let Some(encoded) = encoded {
                params["base64"] = json!(encoded);
            }
            let value = self.call(method, params).await?;
            return Ok(
                json!({"success":true,"action":action,"topContext":top,"value":value,"mutation":true,"trustedInput":false,"synthetic":injected,"injected":injected,"opaqueId":socket}),
            );
        }
        if action == "eventsource-inject" {
            let source = payload.get("source").and_then(Value::as_str);
            let channel = payload.get("channel").and_then(Value::as_str);
            if source.is_none() && channel.is_none() {
                return Err(bad_request("source (preferred) or channel is required"));
            }
            if source.is_some_and(|value| !value.starts_with("es-"))
                || channel.is_some_and(|value| {
                    value.len() > 20
                        || value.starts_with('0')
                        || value
                            .parse::<u64>()
                            .ok()
                            .filter(|number| *number > 0)
                            .is_none()
                })
            {
                return Err(bad_request("EventSource ID is invalid"));
            }
            let data = required_str(payload, "data")?;
            let event = payload
                .get("event")
                .and_then(Value::as_str)
                .unwrap_or("message");
            let id = payload.get("id").and_then(Value::as_str).unwrap_or("");
            if data.len() > network_stream_limit() || event.len() > 1024 || id.len() > 4096 {
                return Err(bad_request(
                    "EventSource injection exceeds its bounded fields",
                ));
            }
            let requested_context = payload.get("source_context").and_then(Value::as_str);
            let (_, _, _, events) = self.browser()?.network_journal_snapshot(&top);
            let retained = normalize_eventsource_events(&events, true)
                .into_iter()
                .any(|entry| {
                    source.is_none_or(|value| {
                        entry.get("source").and_then(Value::as_str) == Some(value)
                    }) && channel.is_none_or(|value| {
                        entry.get("channel").and_then(Value::as_str) == Some(value)
                    })
                });
            if !retained {
                return Err(not_found("EventSource ID is not retained for this context"));
            }
            let source_context = requested_context.unwrap_or(&top);
            let mut params = json!({"context":source_context,"data":data,"event":event,"id":id});
            if let Some(source) = source {
                params["source"] = json!(source);
            } else if let Some(channel) = channel {
                params["channel"] = json!(channel);
            }
            let value = self
                .call("agentfox:browser.eventSourceInject", params)
                .await?;
            return Ok(
                json!({"success":true,"action":action,"topContext":top,"value":value,"mutation":true,"trustedInput":false,"synthetic":true,"injected":true,"opaqueId":source}),
            );
        }
        if matches!(
            action,
            "intercept"
                | "remove-intercept"
                | "continue"
                | "continue-response"
                | "respond"
                | "fail"
                | "auth"
                | "cache"
        ) {
            return self.network_control(action, &top, payload).await;
        }
        match action {
            "start" => {
                if self.network.get(&top).is_some_and(|capture| {
                    capture.subscription.is_some()
                        || capture.unknown_subscription
                        || capture.collector.is_some()
                        || capture.unknown_collector
                        || capture.streams
                        || capture.journal
                }) {
                    return Err(conflict(
                        "network journal is already recording for this tab",
                    ));
                }
                let max_entries = payload
                    .get("max_entries")
                    .and_then(json_u64)
                    .unwrap_or_else(|| canonical_default("network", "max_entries"))
                    .clamp(1, canonical_maximum("network", "max_entries"))
                    as usize;
                let max_body_bytes = payload
                    .get("max_body_bytes")
                    .and_then(json_u64)
                    .unwrap_or_else(|| canonical_default("network", "max_body_bytes"))
                    .clamp(1, canonical_maximum("network", "max_body_bytes"))
                    as usize;
                let capture_bodies = payload
                    .get("capture_bodies")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let capture_streams = payload
                    .get("capture_streams")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let max_stream_payload_bytes = payload
                    .get("max_stream_payload_bytes")
                    .and_then(json_u64)
                    .unwrap_or_else(|| canonical_default("network", "max_stream_payload_bytes"))
                    .clamp(0, canonical_maximum("network", "max_stream_payload_bytes"))
                    as usize;
                self.browser()?.start_network_journal(&top, max_entries);
                let subscribed = self
                    .call(
                        "session.subscribe",
                        json!({"contexts": [&top], "events": EVENTS}),
                    )
                    .await;
                let subscribed = match subscribed {
                    Ok(value) => value,
                    Err(error) => {
                        self.browser()?.stop_network_journal(&top);
                        return Err(error);
                    }
                };
                let subscription = match subscribed
                    .get("subscription")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                {
                    Some(subscription) => subscription,
                    None => {
                        return self.fail_unknown_network_component(
                            &top,
                            None,
                            true,
                            false,
                            max_body_bytes,
                            "network subscription returned no id",
                        );
                    }
                };
                let collector = if capture_bodies {
                    match self.add_network_collector(&top).await {
                        Ok(collector) => Some(collector),
                        Err(error) if error.message.contains("returned no collector") => {
                            return self.fail_unknown_network_component(
                                &top,
                                Some(subscription),
                                false,
                                true,
                                max_body_bytes,
                                "network collector returned no id",
                            );
                        }
                        Err(error) => {
                            return self
                                .cleanup_network_start(
                                    &top,
                                    subscription,
                                    None,
                                    false,
                                    max_body_bytes,
                                    error,
                                )
                                .await;
                        }
                    }
                } else {
                    None
                };
                if capture_streams {
                    if let Err(error) = self
                        .call(
                            "agentfox:browser.webSocketHistoryStart",
                            json!({"context":&top,"maxEntries":max_entries,"maxPayloadBytes":max_stream_payload_bytes}),
                        )
                        .await
                    {
                        return self
                            .cleanup_network_start(
                                &top,
                                subscription,
                                collector,
                                false,
                                max_body_bytes,
                                error,
                            )
                            .await;
                    }
                }
                let previous = self.network.remove(&top);
                let (retained_bodies, retained_body_order, retained_body_bytes, bodies_dropped) =
                    previous
                        .map(|capture| {
                            (
                                capture.retained_bodies,
                                capture.retained_body_order,
                                capture.retained_body_bytes,
                                capture.bodies_dropped,
                            )
                        })
                        .unwrap_or_default();
                self.network.insert(
                    top.clone(),
                    NetworkCapture {
                        subscription: Some(subscription),
                        unknown_subscription: false,
                        collector,
                        unknown_collector: false,
                        streams: capture_streams,
                        journal: true,
                        poisoned: None,
                        max_body_bytes,
                        retained_bodies,
                        retained_body_order,
                        retained_body_bytes,
                        bodies_dropped,
                    },
                );
                Ok(json!({
                    "success": true,
                    "action": "start",
                    "recording": true,
                    "topContext": top,
                    "captureBodies": capture_bodies,
                    "captureStreams":capture_streams,
                    "bounds": {
                        "maxEntries": max_entries,
                        "maxJournalBytes": 16 * 1024 * 1024,
                        "maxBodyBytes": max_body_bytes,
                        "maxStreamPayloadBytes":max_stream_payload_bytes,
                        "maxCollectorBytes": MAX_NETWORK_COLLECTOR_BYTES,
                        "maxOutputBytes": MAX_JOURNAL_RESULT_BYTES,
                    }
                }))
            }
            "status" => {
                let (recording, dropped, bytes, events) =
                    self.browser()?.network_journal_snapshot(&top);
                let capture = self.network.get(&top);
                let streams = self
                    .call("agentfox:browser.webSocketHistory", json!({"context":&top}))
                    .await?;
                let event_source_events = normalize_eventsource_events(&events, true);
                let (event_source_dropped, event_source_bytes) = self
                    .browser()?
                    .network_journal_method_stats(&top, "agentfox:browser.eventSourceEvent");
                Ok(json!({
                    "success": true,
                    "topContext": top,
                    "recording": recording,
                    "captureBodies": capture.and_then(|value| value.collector.as_ref()).is_some(),
                    "cleanupPending":capture.is_some_and(|value|value.poisoned.is_some()&&(value.subscription.is_some()||value.unknown_subscription||value.collector.is_some()||value.unknown_collector||value.streams||value.journal)),
                    "poisoned":capture.and_then(|value|value.poisoned.as_deref()),
                    "events": events.len(),
                    "bytes": bytes,
                    "dropped": dropped,
                    "streams":{"recording":streams.get("recording"),"events":streams.get("entries").and_then(Value::as_array).map_or(0,Vec::len),"bytes":streams.get("bytes"),"dropped":streams.get("dropped"),"bounds":streams.get("bounds"),"eventSource":{"recording":recording,"events":event_source_events.len(),"bytes":event_source_bytes,"dropped":event_source_dropped,"bounds":{"maxPayloadBytes":network_stream_limit(),"maxJournalBytes":16*1024*1024}}},
                    "capabilities":{"interception":true,"authentication":true,"cacheBehavior":true,"offline":true,"webSocketExistingConnectionSend":true,"throttling":{"supported":true,"scope":"agentfox-http-send-replay-only","packetLevel":false},"sseMessages":{"supported":true,"source":"Firefox nsIEventSourceEventService"}},
                }))
            }
            "list" | "get" | "export" => {
                let include_sensitive = payload
                    .get("include_sensitive")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let include_bodies = payload
                    .get("include_bodies")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let (recording, dropped, bytes, events) =
                    self.browser()?.network_journal_snapshot(&top);
                let stream_history = self
                    .call("agentfox:browser.webSocketHistory", json!({"context":&top}))
                    .await?;
                let custom_websockets = normalize_websocket_events(&events, include_sensitive);
                let uses_custom_websockets = !custom_websockets.is_empty();
                let mut all_streams = if uses_custom_websockets {
                    custom_websockets
                } else {
                    normalize_websocket_history(&stream_history, include_sensitive)
                };
                all_streams.extend(normalize_eventsource_events(&events, include_sensitive));
                let (event_source_dropped, event_source_bytes) = self
                    .browser()?
                    .network_journal_method_stats(&top, "agentfox:browser.eventSourceEvent");
                let (web_socket_dropped, web_socket_bytes) = if uses_custom_websockets {
                    self.browser()?
                        .network_journal_method_stats(&top, "agentfox:browser.webSocketEvent")
                } else {
                    (
                        stream_history
                            .get("dropped")
                            .and_then(Value::as_u64)
                            .unwrap_or(0),
                        stream_history
                            .get("bytes")
                            .and_then(Value::as_u64)
                            .unwrap_or(0) as usize,
                    )
                };
                all_streams.sort_by_key(|entry| entry.get("timestamp").and_then(Value::as_u64));
                let stream_total = all_streams.len();
                let stream_offset =
                    payload.get("stream_offset").and_then(json_u64).unwrap_or(0) as usize;
                let stream_limit = payload
                    .get("stream_limit")
                    .and_then(json_u64)
                    .unwrap_or_else(|| canonical_default("network", "stream_limit"))
                    .clamp(1, canonical_maximum("network", "stream_limit"))
                    as usize;
                let stream_records: Vec<_> = all_streams
                    .into_iter()
                    .skip(stream_offset)
                    .take(stream_limit)
                    .collect();
                let stream_continuation =
                    if stream_offset.saturating_add(stream_records.len()) < stream_total {
                        json!({"offset":stream_offset+stream_records.len(),"limit":stream_limit})
                    } else {
                        Value::Null
                    };
                let mut records = normalize_network_events(&events, include_sensitive);
                records.retain(|record| {
                    payload
                        .get("filter_url")
                        .and_then(Value::as_str)
                        .is_none_or(|value| {
                            record
                                .get("requestData")
                                .and_then(|request| request.get("url"))
                                .and_then(Value::as_str)
                                .is_some_and(|url| url.contains(value))
                        })
                        && payload
                            .get("filter_method")
                            .and_then(Value::as_str)
                            .is_none_or(|value| {
                                record
                                    .get("requestData")
                                    .and_then(|request| request.get("method"))
                                    .and_then(Value::as_str)
                                    .is_some_and(|method| method.eq_ignore_ascii_case(value))
                            })
                        && payload
                            .get("filter_status")
                            .and_then(json_u64)
                            .is_none_or(|value| {
                                record
                                    .get("response")
                                    .and_then(|response| response.get("status"))
                                    .and_then(Value::as_u64)
                                    == Some(value)
                            })
                        && payload
                            .get("filter_event")
                            .and_then(Value::as_str)
                            .is_none_or(|value| {
                                record.get("events").and_then(Value::as_array).is_some_and(
                                    |events| {
                                        events.iter().any(|event| event.as_str() == Some(value))
                                    },
                                )
                            })
                        && payload
                            .get("frame_context")
                            .and_then(Value::as_str)
                            .is_none_or(|value| {
                                record.get("context").and_then(Value::as_str) == Some(value)
                            })
                        && payload
                            .get("failed")
                            .and_then(Value::as_bool)
                            .is_none_or(|value| {
                                record.get("events").and_then(Value::as_array).is_some_and(
                                    |events| {
                                        events.iter().any(|event| {
                                            event.as_str() == Some("network.fetchError")
                                        })
                                    },
                                ) == value
                            })
                });
                let total_records = records.len();
                let mut continuation = Value::Null;
                if action == "get" {
                    let request = required_str(payload, "request")?;
                    records.retain(|record| {
                        record.get("request").and_then(Value::as_str) == Some(request.as_str())
                    });
                    if records.is_empty() {
                        return Err(not_found(format!(
                            "Network request {request:?} was not retained"
                        )));
                    }
                } else {
                    let offset = payload.get("offset").and_then(json_u64).unwrap_or(0) as usize;
                    let max_limit = if include_bodies { 20 } else { 512 };
                    let limit = payload
                        .get("limit")
                        .and_then(json_u64)
                        .unwrap_or_else(|| canonical_default("network", "limit"))
                        .clamp(1, max_limit) as usize;
                    records = records.into_iter().skip(offset).take(limit).collect();
                    if offset.saturating_add(records.len()) < total_records {
                        continuation = json!({"offset":offset+records.len(),"limit":limit});
                    }
                }
                if include_bodies {
                    let capture = self.network.get(&top);
                    let collector = capture.and_then(|value| value.collector.clone());
                    let max_body_bytes = capture
                        .map(|value| value.max_body_bytes)
                        .unwrap_or(network_body_limit());
                    let mut collector_timed_out = false;
                    for record in &mut records {
                        let request = record
                            .get("request")
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        let retained = self
                            .network
                            .get(&top)
                            .and_then(|capture| capture.retained_bodies.get(request))
                            .cloned();
                        let mut raw = if let Some(retained) = retained {
                            retained
                        } else if collector_timed_out {
                            json!({"request":null,"response":null,"metadata":{"request":{"error":"body collection skipped after collector timeout"},"response":{"error":"body collection skipped after collector timeout"}}})
                        } else if !network_record_complete(record) {
                            json!({"request":null,"response":null,"metadata":{"request":{"error":"request is not complete"},"response":{"error":"request is not complete"}}})
                        } else if let Some(collector) = collector.as_deref() {
                            self.collect_network_bodies(&top, collector, request, max_body_bytes)
                                .await
                        } else {
                            json!({"request":null,"response":null,"metadata":{"request":{"error":"body was not retained"},"response":{"error":"body was not retained"}}})
                        };
                        collector_timed_out |= network_body_collection_timed_out(&raw);
                        let metadata = raw
                            .as_object_mut()
                            .and_then(|object| object.remove("metadata"))
                            .unwrap_or_else(|| json!({}));
                        let bodies = if include_sensitive {
                            raw
                        } else {
                            redact_network_bodies(raw)
                        };
                        if let Some(object) = record.as_object_mut() {
                            object.insert("bodies".into(), bodies);
                            object.insert("bodyMetadata".into(), metadata);
                        }
                    }
                }
                let capture = self.network.get(&top);
                let active_body_collector =
                    capture.and_then(|value| value.collector.as_ref()).is_some();
                let retained_body_records = capture.map_or(0, |value| value.retained_bodies.len());
                let body_hint = if !include_bodies {
                    "set include_bodies=true (CLI: --include-bodies) to return bodies"
                } else if !active_body_collector && retained_body_records == 0 {
                    "bodies were not captured; start monitoring before the request with capture_bodies=true"
                } else if !include_sensitive {
                    "body values are redacted; set include_sensitive=true (CLI: --include-sensitive) to reveal them"
                } else {
                    "body values are included when Firefox retained them"
                };
                let body_stats=capture.map(|value|json!({"retained":value.retained_bodies.len(),"bytes":value.retained_body_bytes,"dropped":value.bodies_dropped})).unwrap_or_else(||json!({"retained":0,"bytes":0,"dropped":0}));
                let report = json!({
                    "success": true,
                    "topContext": top,
                    "sensitive": include_sensitive,
                    "records": records,
                    "bodyCapture":{"requested":include_bodies,"enabled":active_body_collector||retained_body_records>0,"active":active_body_collector,"retainedRecords":retained_body_records,"valuesVisible":include_bodies&&include_sensitive,"hint":body_hint},
                    "truncated": !continuation.is_null() || dropped>0,
                    "continuation": continuation,
                    "bounds": {"totalRecords":total_records,"maxResultBytes":MAX_JOURNAL_RESULT_BYTES,"maxRetainedBodyBytes":MAX_NETWORK_COLLECTOR_BYTES},
                    "bodyRetention":body_stats,
                    "journal": {"bytes": bytes, "dropped": dropped},
                    "streams":{"records":stream_records,"totalRecords":stream_total,"continuation":stream_continuation,"recording":recording,"bytes":web_socket_bytes.saturating_add(event_source_bytes),"dropped":web_socket_dropped.saturating_add(event_source_dropped),"bounds":{"webSocket":stream_history.get("bounds"),"eventSource":{"maxPayloadBytes":network_stream_limit(),"maxJournalBytes":16*1024*1024,"retention":"network journal with per-method accounting"}}},
                });
                let encoded = serde_json::to_vec(&report)
                    .map_err(|error| internal(format!("encode network journal: {error}")))?;
                if encoded.len() > MAX_JOURNAL_RESULT_BYTES {
                    return Err(bad_request(
                        "network journal result exceeded 8 MiB; lower --limit or omit bodies",
                    ));
                }
                if action == "export" {
                    let path = PathBuf::from(required_str(payload, "path")?);
                    secure_output(&path, &encoded).map_err(internal)?;
                    Ok(
                        json!({"success": true, "path": path, "bytes": encoded.len(), "mode": "0600"}),
                    )
                } else {
                    Ok(report)
                }
            }
            "clear" => {
                self.call(
                    "agentfox:browser.webSocketHistoryClear",
                    json!({"context":&top}),
                )
                .await?;
                if self.network.get(&top).is_some_and(|capture| {
                    capture.unknown_collector || capture.unknown_subscription
                }) {
                    return self.fail_lifecycle(internal(
                        "network component id is unknown; clear cannot be completed",
                    ));
                }
                if let Some(old) = self
                    .network
                    .get(&top)
                    .and_then(|capture| capture.collector.clone())
                {
                    let replacement = match self.add_network_collector(&top).await {
                        Ok(replacement) => replacement,
                        Err(error) if error.message.contains("returned no collector") => {
                            let message = "replacement network collector returned no id";
                            if let Some(capture) = self.network.get_mut(&top) {
                                capture.unknown_collector = true;
                                capture.poisoned = Some(message.into());
                            }
                            return self.fail_lifecycle(internal(message));
                        }
                        Err(error) => return Err(error),
                    };
                    if let Err(error) = self
                        .call("network.removeDataCollector", json!({"collector": old}))
                        .await
                    {
                        if let Err(rollback) = self
                            .call(
                                "network.removeDataCollector",
                                json!({"collector":replacement}),
                            )
                            .await
                        {
                            return self.fail_lifecycle(internal(format!(
                                "{}; replacement collector rollback failed: {}",
                                error.message, rollback.message
                            )));
                        }
                        return Err(error);
                    }
                    if let Some(capture) = self.network.get_mut(&top) {
                        capture.collector = Some(replacement);
                    }
                }
                self.browser()?.clear_network_journal(&top);
                if let Some(capture) = self.network.get_mut(&top) {
                    capture.retained_bodies.clear();
                    capture.retained_body_order.clear();
                    capture.retained_body_bytes = 0;
                    capture.bodies_dropped = 0;
                }
                Ok(json!({"success": true, "topContext": top, "action": "clear"}))
            }
            "stop" => {
                let capture = self
                    .network
                    .get(&top)
                    .ok_or_else(|| not_found("No network journal exists for this tab"))?;
                let subscription = capture.subscription.clone();
                let collector = capture.collector.clone();
                let streams_active = capture.streams;
                let max_body_bytes = capture.max_body_bytes;
                if capture.unknown_subscription || capture.unknown_collector {
                    return self.fail_lifecycle(internal(
                        "network component id is unknown; cleanup cannot be completed",
                    ));
                }
                if let Some(subscription) = subscription {
                    if let Err(error) = self
                        .call(
                            "session.unsubscribe",
                            json!({"subscriptions": [subscription]}),
                        )
                        .await
                    {
                        if let Some(capture) = self.network.get_mut(&top) {
                            capture.poisoned = Some(error.message.clone());
                        }
                        return self.fail_lifecycle(error);
                    }
                    if let Some(capture) = self.network.get_mut(&top) {
                        capture.subscription = None;
                    }
                }
                let streams = if streams_active {
                    let streams = match self
                        .call(
                            "agentfox:browser.webSocketHistoryStop",
                            json!({"context":&top}),
                        )
                        .await
                    {
                        Ok(streams) => streams,
                        Err(error) => {
                            if let Some(capture) = self.network.get_mut(&top) {
                                capture.poisoned = Some(error.message.clone());
                            }
                            return self.fail_lifecycle(error);
                        }
                    };
                    if let Some(capture) = self.network.get_mut(&top) {
                        capture.streams = false;
                    }
                    streams
                } else {
                    json!({"entries":[],"bytes":0,"dropped":0})
                };
                let mut unretained = 0usize;
                if let Some(collector) = collector.as_deref() {
                    if payload
                        .get("retain_bodies")
                        .and_then(Value::as_bool)
                        .unwrap_or(true)
                    {
                        let (_, _, _, events) = self.browser()?.network_journal_snapshot(&top);
                        let records = normalize_network_events(&events, true);
                        unretained = records.len().saturating_sub(256);
                        for request in records.into_iter().take(256).filter_map(|record| {
                            record
                                .get("request")
                                .and_then(Value::as_str)
                                .map(str::to_string)
                        }) {
                            self.collect_network_bodies(&top, collector, &request, max_body_bytes)
                                .await;
                        }
                    }
                    if let Err(error) = self
                        .call(
                            "network.removeDataCollector",
                            json!({"collector":collector}),
                        )
                        .await
                    {
                        if let Some(capture) = self.network.get_mut(&top) {
                            capture.poisoned = Some(error.message.clone());
                        }
                        return self.fail_lifecycle(error);
                    }
                    if let Some(capture) = self.network.get_mut(&top) {
                        capture.collector = None;
                    }
                }
                let (_, journal_dropped, journal_bytes, journal_events) =
                    self.browser()?.network_journal_snapshot(&top);
                let sse_events = normalize_eventsource_events(&journal_events, true).len();
                let (sse_dropped, sse_bytes) = self
                    .browser()?
                    .network_journal_method_stats(&top, "agentfox:browser.eventSourceEvent");
                if self
                    .network
                    .get(&top)
                    .is_some_and(|capture| capture.journal)
                {
                    self.browser()?.stop_network_journal(&top);
                }
                if let Some(capture) = self.network.get_mut(&top) {
                    capture.subscription = None;
                    capture.collector = None;
                    capture.journal = false;
                    capture.poisoned = None;
                }
                let retained=self.network.get(&top).map(|capture|json!({"records":capture.retained_bodies.len(),"bytes":capture.retained_body_bytes,"dropped":capture.bodies_dropped,"notRetained":unretained})).unwrap_or(Value::Null);
                Ok(
                    json!({"success":true,"topContext":top,"action":"stop","historyRetained":true,"bodyRetention":retained,"journal":{"bytes":journal_bytes,"dropped":journal_dropped},"streamRetention":{"events":streams.get("entries").and_then(Value::as_array).map_or(0,Vec::len)+sse_events,"bytes":streams.get("bytes").and_then(Value::as_u64).unwrap_or(0)+sse_bytes as u64,"dropped":streams.get("dropped").and_then(Value::as_u64).unwrap_or(0)+sse_dropped}}),
                )
            }
            _ => Err(bad_request(format!("Unknown network action: {action}"))),
        }
    }

    pub(super) fn retain_network_bodies(&mut self, top: &str, request: &str, bodies: Value) {
        let size = serde_json::to_vec(&bodies).map_or(0, |value| value.len());
        let Some(capture) = self.network.get_mut(top) else {
            return;
        };
        if let Some(old) = capture.retained_bodies.remove(request) {
            capture.retained_body_bytes = capture
                .retained_body_bytes
                .saturating_sub(serde_json::to_vec(&old).map_or(0, |value| value.len()));
            capture.retained_body_order.retain(|value| value != request);
        }
        while !capture.retained_body_order.is_empty()
            && capture.retained_body_bytes.saturating_add(size) > MAX_NETWORK_COLLECTOR_BYTES
        {
            if let Some(old) = capture.retained_body_order.pop_front() {
                if let Some(value) = capture.retained_bodies.remove(&old) {
                    capture.retained_body_bytes = capture
                        .retained_body_bytes
                        .saturating_sub(serde_json::to_vec(&value).map_or(0, |value| value.len()));
                    capture.bodies_dropped = capture.bodies_dropped.saturating_add(1);
                }
            }
        }
        if size > MAX_NETWORK_COLLECTOR_BYTES {
            capture.bodies_dropped = capture.bodies_dropped.saturating_add(1);
            return;
        }
        capture.retained_body_bytes = capture.retained_body_bytes.saturating_add(size);
        capture.retained_body_order.push_back(request.into());
        capture.retained_bodies.insert(request.into(), bodies);
    }

    pub(super) async fn collect_network_bodies(
        &mut self,
        top: &str,
        collector: &str,
        request: &str,
        max_body_bytes: usize,
    ) -> Value {
        let (request_body, request_metadata) = self
            .network_body(collector, request, "request", max_body_bytes)
            .await;
        let (response_body, response_metadata) = if request_metadata
            .get("error")
            .and_then(Value::as_str)
            .is_some_and(|error| error.contains("timed out"))
        {
            (
                Value::Null,
                json!({"error":"body collection skipped after collector timeout"}),
            )
        } else {
            self.network_body(collector, request, "response", max_body_bytes)
                .await
        };
        let bodies = json!({
            "request":request_body,
            "response":response_body,
            "metadata":{"request":request_metadata,"response":response_metadata},
        });
        self.retain_network_bodies(top, request, bodies.clone());
        bodies
    }

    pub(super) async fn network_body(
        &self,
        collector: &str,
        request: &str,
        data_type: &str,
        max_body_bytes: usize,
    ) -> (Value, Value) {
        let result = match self
            .call(
                "network.getData",
                json!({"collector": collector, "request": request, "dataType": data_type}),
            )
            .await
        {
            Ok(result) => result,
            Err(error) => {
                return (
                    Value::Null,
                    json!({"error":error.message,"code":error.code}),
                )
            }
        };
        let Some(bytes) = result.get("bytes") else {
            return (Value::Null, json!({"error":"missing bytes"}));
        };
        let kind = bytes
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let raw = bytes
            .get("value")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let decoded = match kind {
            "string" => raw.as_bytes().to_vec(),
            "base64" => match base64::engine::general_purpose::STANDARD.decode(raw) {
                Ok(value) => value,
                Err(_) => return (Value::Null, json!({"error":"invalid base64"})),
            },
            _ => return (Value::Null, json!({"error":"unknown encoding"})),
        };
        let captured = decoded.len().min(max_body_bytes);
        let value = if kind == "string" {
            String::from_utf8_lossy(&decoded[..captured]).into_owned()
        } else {
            base64::engine::general_purpose::STANDARD.encode(&decoded[..captured])
        };
        (
            json!(value),
            json!({
                "capturedBytes": captured,
                "encoding": kind,
                "empty": decoded.is_empty(),
                "sha1": format!("{:x}", Sha1::digest(&decoded)),
                "size": decoded.len(),
                "truncated": captured < decoded.len(),
            }),
        )
    }
}
