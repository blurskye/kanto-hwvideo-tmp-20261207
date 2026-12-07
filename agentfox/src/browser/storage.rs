use super::*;

pub(super) fn cookie_domain_matches(cookie: &Value, requested: &str) -> bool {
    let Some(domain) = cookie.get("domain").and_then(Value::as_str) else {
        return false;
    };
    let domain = domain.trim_start_matches('.').to_ascii_lowercase();
    let requested = requested.trim_start_matches('.').to_ascii_lowercase();
    !requested.is_empty() && (domain == requested || domain.ends_with(&format!(".{requested}")))
}

pub(super) fn netscape_cookie_jar(cookies: &[Value]) -> Result<Vec<u8>, DaemonError> {
    let mut output = String::from("# Netscape HTTP Cookie File\n# Exported by AgentFox\n\n");
    for cookie in cookies {
        let domain = cookie
            .get("domain")
            .and_then(Value::as_str)
            .ok_or_else(|| bad_request("cannot export a cookie without a domain"))?;
        let path = cookie.get("path").and_then(Value::as_str).unwrap_or("/");
        let name = cookie
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| bad_request("cannot export a cookie without a name"))?;
        let value = cookie
            .get("value")
            .and_then(Value::as_str)
            .ok_or_else(|| bad_request("cannot export a cookie without a string value"))?;
        if [domain, path, name, value]
            .iter()
            .any(|value| value.contains(['\t', '\r', '\n']))
        {
            return Err(bad_request(
                "Netscape cookie fields cannot contain tabs or newlines",
            ));
        }
        let http_only = cookie
            .get("httpOnly")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let domain_field = if http_only {
            format!("#HttpOnly_{domain}")
        } else {
            domain.to_string()
        };
        let include_subdomains = domain.starts_with('.');
        let secure = cookie
            .get("secure")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let expiry = cookie.get("expiry").and_then(json_u64).unwrap_or(0);
        output.push_str(&format!(
            "{domain_field}\t{}\t{path}\t{}\t{expiry}\t{name}\t{value}\n",
            if include_subdomains { "TRUE" } else { "FALSE" },
            if secure { "TRUE" } else { "FALSE" },
        ));
    }
    Ok(output.into_bytes())
}

impl BrowserState {
    pub(super) async fn cookie_inventory(
        &self,
        filter: Value,
        partition: Value,
        max_cookies: usize,
    ) -> Result<(Vec<Value>, usize, Value), DaemonError> {
        let result = self
            .call(
                "storage.getCookies",
                json!({"filter":filter,"partition":partition}),
            )
            .await?;
        let mut cookies = result
            .get("cookies")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let dropped = cookies.len().saturating_sub(max_cookies);
        cookies.truncate(max_cookies);
        Ok((
            cookies,
            dropped,
            result
                .get("partitionKey")
                .cloned()
                .unwrap_or_else(|| json!({})),
        ))
    }

    pub(super) fn cookie_partition(&self, payload: &Value) -> Result<Value, DaemonError> {
        if let Some(context) = payload.get("context").and_then(Value::as_str) {
            if self.context_top.get(context) != Some(&self.active_context) {
                return Err(bad_request(format!(
                    "Context {context:?} is outside the active tab"
                )));
            }
            return Ok(json!({"type":"context","context":context}));
        }
        if payload.get("source_origin").is_some() || payload.get("user_context").is_some() {
            let mut partition = json!({"type":"storageKey"});
            if let Some(value) = payload.get("source_origin").and_then(Value::as_str) {
                partition["sourceOrigin"] = json!(value);
            }
            if let Some(value) = payload.get("user_context").and_then(Value::as_str) {
                partition["userContext"] = json!(value);
            }
            return Ok(partition);
        }
        Ok(Value::Null)
    }

    pub(super) async fn cookies(&self, payload: &Value) -> Result<Value, DaemonError> {
        let action = payload
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("list");
        match action {
            "list" | "export" => {
                let sensitive = payload
                    .get("include_sensitive")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let mut filter = Map::new();
                if let Some(value) = payload.get("name").and_then(Value::as_str) {
                    filter.insert("name".into(), json!(value));
                }
                if let Some(value) = payload
                    .get(if action == "export" {
                        "cookie_path"
                    } else {
                        "path"
                    })
                    .and_then(Value::as_str)
                {
                    filter.insert("path".into(), json!(value));
                }
                let requested_domain = payload.get("domain").and_then(Value::as_str);
                let max_cookies = payload
                    .get("max_cookies")
                    .and_then(json_u64)
                    .unwrap_or_else(|| canonical_default("cookies", "max_cookies"))
                    .clamp(1, canonical_maximum("cookies", "max_cookies"))
                    as usize;
                let inventory_limit = if requested_domain.is_some() {
                    canonical_maximum("cookies", "max_cookies") as usize
                } else {
                    max_cookies
                };
                let partition = self.cookie_partition(payload)?;
                let (mut raw_cookies, inventory_dropped, partition_key) = self
                    .cookie_inventory(Value::Object(filter), partition, inventory_limit)
                    .await?;
                if let Some(domain) = requested_domain {
                    raw_cookies.retain(|cookie| cookie_domain_matches(cookie, domain));
                }
                let dropped = inventory_dropped + raw_cookies.len().saturating_sub(max_cookies);
                raw_cookies.truncate(max_cookies);
                let cookies = raw_cookies
                    .iter()
                    .map(|cookie| {
                        let mut cookie = cookie_to_json(cookie);
                        if !sensitive {
                            cookie["value"] = json!("<redacted>");
                        }
                        cookie
                    })
                    .collect::<Vec<_>>();
                let format = payload
                    .get("format")
                    .and_then(Value::as_str)
                    .unwrap_or("json");
                if format == "netscape" && !sensitive {
                    return Err(bad_request(
                        "Netscape cookie export requires include_sensitive=true",
                    ));
                }
                let report = json!({"success":true,"cookies":cookies,"partitionKey":partition_key,"sensitive":sensitive,"explicitSensitiveAccess":sensitive,"truncated":dropped>0,"dropped":dropped,"bounds":{"maxCookies":max_cookies,"maxOutputBytes":MAX_JOURNAL_RESULT_BYTES}});
                let encoded = if format == "netscape" {
                    netscape_cookie_jar(&cookies)?
                } else {
                    serde_json::to_vec(&report)
                        .map_err(|error| internal(format!("encode cookies: {error}")))?
                };
                if encoded.len() > MAX_JOURNAL_RESULT_BYTES {
                    return Err(bad_request(
                        "cookie result exceeds 8 MiB; lower max_cookies",
                    ));
                }
                if action == "export" {
                    let path = PathBuf::from(required_str(payload, "path")?);
                    secure_output(&path, &encoded).map_err(internal)?;
                    Ok(
                        json!({"success":true,"path":path,"bytes":encoded.len(),"mode":"0600","format":format,"sensitive":sensitive,"cookies":cookies.len(),"truncated":dropped>0,"dropped":dropped}),
                    )
                } else {
                    Ok(report)
                }
            }
            "import" => {
                ensure_json_limit(payload, 8 * 1024 * 1024, "cookie import")?;
                let cookies = payload
                    .get("cookies")
                    .and_then(Value::as_array)
                    .ok_or_else(|| bad_request("cookies import requires an array"))?;
                if cookies.len() > 1024 {
                    return Err(bad_request("cookie import is limited to 1024 cookies"));
                }
                let partition = self.cookie_partition(payload)?;
                for cookie in cookies {
                    let mut cookie = cookie.clone();
                    let object = cookie
                        .as_object_mut()
                        .ok_or_else(|| bad_request("each imported cookie must be an object"))?;
                    let value = object
                        .get("value")
                        .and_then(Value::as_str)
                        .ok_or_else(|| bad_request("imported cookie value must be a string"))?;
                    object.insert("value".into(), json!({"type":"string","value":value}));
                    self.call(
                        "storage.setCookie",
                        json!({"cookie":cookie,"partition":partition.clone()}),
                    )
                    .await?;
                }
                Ok(
                    json!({"success":true,"imported":cookies.len(),"mutation":true,"trustedInput":false,"explicitSensitiveAccess":true}),
                )
            }
            "set" => {
                let name = required_str(payload, "name")?;
                let value = required_str(payload, "value")?;
                let current_url = self.eval_value("location.href", false).await?;
                let current_url = current_url
                    .as_str()
                    .and_then(|value| url::Url::parse(value).ok());
                let domain = payload
                    .get("domain")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| current_url.as_ref()?.host_str().map(str::to_string))
                    .ok_or_else(|| {
                        bad_request("cookie domain is required outside an http(s) page")
                    })?;
                let mut cookie = json!({
                    "domain": domain,
                    "name": name,
                    "path": payload.get("path").and_then(Value::as_str).unwrap_or("/"),
                    "value": {"type": "string", "value": value},
                });
                if let Some(secure) = payload
                    .get("secure")
                    .and_then(Value::as_bool)
                    .or_else(|| current_url.as_ref().map(|url| url.scheme() == "https"))
                {
                    cookie["secure"] = Value::Bool(secure);
                }
                if let Some(expiry) = payload.get("expiry").and_then(json_u64) {
                    cookie["expiry"] = json!(expiry);
                }
                let partition = self.cookie_partition(payload)?;
                self.call(
                    "storage.setCookie",
                    json!({"cookie":cookie,"partition":partition}),
                )
                .await?;
                Ok(json!({"success": true, "explicitSensitiveAccess": true}))
            }
            "clear" => {
                let mut filter = Map::new();
                for key in ["domain", "name", "path"] {
                    if let Some(value) = payload.get(key).and_then(Value::as_str) {
                        filter.insert(key.to_string(), json!(value));
                    }
                }
                let partition = self.cookie_partition(payload)?;
                self.call(
                    "storage.deleteCookies",
                    json!({"filter":filter,"partition":partition}),
                )
                .await?;
                Ok(json!({"success": true, "explicitSensitiveAccess": true}))
            }
            _ => Err(bad_request(format!("Unknown cookies action: {action}"))),
        }
    }

    pub(super) async fn storage(&self, payload: &Value) -> Result<Value, DaemonError> {
        let area = required_str(payload, "area")?;
        let storage =
            match area.as_str() {
                "local" => "localStorage",
                "session" => "sessionStorage",
                "all" | "indexeddb" | "cache" | "opfs" | "workers" => {
                    return self.deep_storage(&area, payload).await;
                }
                _ => return Err(bad_request(
                    "storage area must be local, session, all, indexeddb, cache, opfs, or workers",
                )),
            };
        let action = payload
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("list");
        let sensitive = payload
            .get("include_sensitive")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut contexts = if payload
            .get("all_frames")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            self.context_top
                .iter()
                .filter(|(_, top)| *top == &self.active_context)
                .map(|(context, _)| context.clone())
                .collect::<Vec<_>>()
        } else if let Some(values) = payload.get("contexts").and_then(Value::as_array) {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        } else {
            vec![payload
                .get("context")
                .and_then(Value::as_str)
                .unwrap_or_else(|| self.scope_context())
                .to_string()]
        };
        contexts.sort();
        contexts.dedup();
        if contexts.is_empty() || contexts.len() > MAX_CONTEXTS {
            return Err(bad_request(
                "Web Storage context selection must contain 1 through 256 contexts",
            ));
        }
        for context in &contexts {
            if self.context_top.get(context) != Some(&self.active_context) {
                return Err(bad_request(format!(
                    "Context {context:?} is outside the active tab"
                )));
            }
        }
        if action == "list" && contexts.len() > 1 {
            let mut values = Vec::with_capacity(contexts.len());
            for context in contexts {
                let origin = self
                    .eval_value_in(&context, "location.origin", false)
                    .await?;
                let value = self
                    .eval_value_in(
                        &context,
                        &format!("Object.fromEntries(Object.entries({storage}))"),
                        false,
                    )
                    .await?;
                values.push(json!({"context":context,"origin":origin,"value":if sensitive{value}else{redact_storage_object(value)}}));
            }
            return Ok(
                json!({"success":true,"area":area,"contexts":values,"sensitive":sensitive,"explicitSensitiveAccess":sensitive,"bounds":{"maxContexts":MAX_CONTEXTS}}),
            );
        }
        let context = &contexts[0];
        let mut value = match action {
            "list" => {
                self.eval_value_in(
                    context,
                    &format!("Object.fromEntries(Object.entries({storage}))"),
                    false,
                )
                .await?
            }
            "get" => {
                let key = required_str(payload, "key")?;
                self.eval_value_in(
                    context,
                    &format!(
                        "{storage}.getItem({})",
                        serde_json::to_string(&key).map_err(|error| internal(error.to_string()))?
                    ),
                    false,
                )
                .await?
            }
            "set" => {
                ensure_json_limit(payload, 1024 * 1024, "Web Storage mutation")?;
                let key = required_str(payload, "key")?;
                let value = required_str(payload, "value")?;
                self.eval_value_in(
                    context,
                    &format!(
                        "{storage}.setItem({}, {})",
                        serde_json::to_string(&key).map_err(|error| internal(error.to_string()))?,
                        serde_json::to_string(&value)
                            .map_err(|error| internal(error.to_string()))?
                    ),
                    false,
                )
                .await?;
                Value::Null
            }
            "clear" => {
                self.eval_value_in(context, &format!("{storage}.clear()"), false)
                    .await?;
                Value::Null
            }
            _ => return Err(bad_request(format!("Unknown storage action: {action}"))),
        };
        if !sensitive && matches!(action, "list" | "get") {
            value = if action == "list" {
                redact_storage_object(value)
            } else if value.is_null() {
                Value::Null
            } else {
                json!("<redacted>")
            };
        }
        Ok(
            json!({"success":true,"area":area,"action":action,"context":context,"value":value,"sensitive":sensitive,"explicitSensitiveAccess":sensitive,"mutation":matches!(action,"set"|"clear"),"trustedInput":false}),
        )
    }

    pub(super) async fn clipboard_command(&self, payload: &Value) -> Result<Value, DaemonError> {
        let action = payload
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("read");
        match action {
            "read" => {
                let sensitive = payload
                    .get("include_sensitive")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let value = self
                    .call(
                        "agentfox:browser.clipboardRead",
                        json!({"includeSensitive":sensitive}),
                    )
                    .await?;
                Ok(json!({"success":true,"action":action,"value":value,"sensitive":sensitive}))
            }
            "write" => {
                let value = required_str(payload, "value")?;
                if value.len() > 1024 * 1024 {
                    return Err(bad_request("clipboard text is limited to 1 MiB"));
                }
                let result = self
                    .call("agentfox:browser.clipboardWrite", json!({"value":value}))
                    .await?;
                Ok(
                    json!({"success":true,"action":action,"value":result,"mutation":true,"trustedInput":false}),
                )
            }
            "clear" => {
                let value = self
                    .call("agentfox:browser.clipboardClear", json!({}))
                    .await?;
                Ok(
                    json!({"success":true,"action":action,"value":value,"mutation":true,"trustedInput":false}),
                )
            }
            _ => Err(bad_request(
                "clipboard action must be read, write, or clear",
            )),
        }
    }

    pub(super) async fn permissions_command(&self, payload: &Value) -> Result<Value, DaemonError> {
        let action = payload
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("list");
        let origin = match payload.get("origin").and_then(Value::as_str) {
            Some(value) => value.to_string(),
            None => self
                .eval_value("location.origin", false)
                .await?
                .as_str()
                .unwrap_or_default()
                .to_string(),
        };
        if !origin.starts_with("http://") && !origin.starts_with("https://") {
            return Err(bad_request(
                "permissions require an explicit HTTP(S) origin",
            ));
        }
        match action {
            "list" => {
                let value = self
                    .call("agentfox:browser.permissions", json!({"origin":origin}))
                    .await?;
                Ok(json!({"success":true,"origin":origin,"value":value}))
            }
            "set" | "reset" => {
                let name = required_str(payload, "name")?;
                let state = if action == "reset" {
                    "prompt".to_string()
                } else {
                    required_str(payload, "state")?
                };
                if !matches!(state.as_str(), "granted" | "denied" | "prompt") {
                    return Err(bad_request(
                        "permission state must be granted, denied, or prompt",
                    ));
                }
                self.call(
                    "permissions.setPermission",
                    json!({"descriptor":{"name":name},"state":state,"origin":origin}),
                )
                .await?;
                Ok(
                    json!({"success":true,"origin":origin,"name":name,"state":state,"mutation":true,"trustedInput":false,"standardBiDi":true}),
                )
            }
            "reset-all" => {
                let value = self
                    .call(
                        "agentfox:browser.permissionsReset",
                        json!({"origin":origin}),
                    )
                    .await?;
                Ok(
                    json!({"success":true,"origin":origin,"value":value,"mutation":true,"trustedInput":false}),
                )
            }
            _ => Err(bad_request(format!("Unknown permissions action: {action}"))),
        }
    }

    pub(super) async fn browsing_data_command(
        &self,
        payload: &Value,
    ) -> Result<Value, DaemonError> {
        let origin = required_str(payload, "origin")?;
        let types = payload
            .get("types")
            .and_then(Value::as_array)
            .ok_or_else(|| bad_request("browsing-data types must be a non-empty array"))?;
        if types.is_empty() || types.len() > 16 || !types.iter().all(Value::is_string) {
            return Err(bad_request(
                "browsing-data types must contain 1 to 16 strings",
            ));
        }
        let value = self
            .call(
                "agentfox:browser.clearData",
                json!({"origin":origin,"types":types}),
            )
            .await?;
        Ok(
            json!({"success":true,"origin":origin,"types":types,"value":value,"mutation":true,"trustedInput":false}),
        )
    }

    pub(super) async fn download_command(&mut self, payload: &Value) -> Result<Value, DaemonError> {
        let top = self.active_context.clone();
        self.download_command_for(&top, payload).await
    }

    pub(super) async fn download_command_for(
        &mut self,
        context: &str,
        payload: &Value,
    ) -> Result<Value, DaemonError> {
        let action = payload
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("list");
        let top = context.to_owned();
        match action {
            "start" => {
                if self.downloads.get(&top).is_some_and(|capture| {
                    capture.subscription.is_some()
                        || capture.unknown_subscription
                        || capture.behavior
                        || capture.journal
                }) {
                    return Err(conflict(
                        "download monitoring is already active for this tab",
                    ));
                }
                let directory = PathBuf::from(required_str(payload, "path")?);
                prepare_private_directory(&directory).map_err(bad_request)?;
                self.call(
                    "browser.setDownloadBehavior",
                    json!({"downloadBehavior":{"type":"allowed","destinationFolder":directory}}),
                )
                .await?;
                let subscribed = self.call("session.subscribe", json!({"events":["browsingContext.downloadWillBegin","browsingContext.downloadEnd"],"contexts":[top]})).await;
                let subscribed = match subscribed {
                    Ok(value) => value,
                    Err(error) => {
                        return self
                            .cleanup_download_start(&top, directory, None, error)
                            .await;
                    }
                };
                let subscription = match subscribed
                    .get("subscription")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                {
                    Some(subscription) => subscription,
                    None => {
                        return self.fail_unknown_download_start(
                            &top,
                            directory,
                            "download subscription returned no id",
                        );
                    }
                };
                self.browser()?.start_download_journal(&top, 512);
                self.downloads.insert(
                    top.clone(),
                    DownloadCapture {
                        subscription: Some(subscription),
                        unknown_subscription: false,
                        behavior: true,
                        journal: true,
                        directory: directory.clone(),
                        poisoned: None,
                    },
                );
                Ok(
                    json!({"success":true,"recording":true,"topContext":top,"directory":directory,"bounds":{"events":512}}),
                )
            }
            "status" => {
                let (recording, dropped, bytes, events) =
                    self.browser()?.download_journal_snapshot(&top);
                let capture = self.downloads.get(&top);
                Ok(
                    json!({"success":true,"recording":recording,"topContext":top,"events":events.len(),"bytes":bytes,"dropped":dropped,"directory":capture.map(|capture| &capture.directory),"cleanupPending":capture.is_some_and(|capture|capture.poisoned.is_some()&&(capture.subscription.is_some()||capture.unknown_subscription||capture.behavior||capture.journal)),"poisoned":capture.and_then(|capture|capture.poisoned.as_deref())}),
                )
            }
            "list" => {
                let sensitive = payload
                    .get("include_sensitive")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let (_, dropped, bytes, events) = self.browser()?.download_journal_snapshot(&top);
                let mut records = normalize_downloads(&events, true);
                if let Some(capture) = self.downloads.get(&top) {
                    secure_download_records(&capture.directory, &mut records)?;
                }
                if !sensitive {
                    for record in &mut records {
                        if let Some(object) = record.as_object_mut() {
                            object.remove("filepath");
                            if let Some(url) = object.get_mut("url") {
                                *url = json!(redact_journal_url(
                                    url.as_str().unwrap_or_default(),
                                    false
                                ));
                            }
                        }
                    }
                }
                let managed = self
                    .call(
                        "agentfox:browser.downloads",
                        json!({"includeSensitive":sensitive}),
                    )
                    .await?;
                Ok(
                    json!({"success":true,"topContext":top,"records":records,"managed":managed,"dropped":dropped,"bytes":bytes,"sensitive":sensitive}),
                )
            }
            "wait" => {
                let timeout = payload
                    .get("timeout_ms")
                    .and_then(json_u64)
                    .unwrap_or(30_000)
                    .clamp(1, 120_000);
                let navigation = payload.get("navigation").and_then(Value::as_str);
                let sensitive = payload
                    .get("include_sensitive")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let deadline = Instant::now() + Duration::from_millis(timeout);
                loop {
                    let (_, dropped, bytes, events) =
                        self.browser()?.download_journal_snapshot(&top);
                    let records = normalize_downloads(&events, true);
                    if let Some(record) = records.iter().rev().find(|record| {
                        record.get("status").and_then(Value::as_str).is_some()
                            && navigation.is_none_or(|id| {
                                record.get("navigation").and_then(Value::as_str) == Some(id)
                            })
                    }) {
                        if let (Some(capture), Some(path)) = (
                            self.downloads.get(&top),
                            record.get("filepath").and_then(Value::as_str),
                        ) {
                            let _ = secure_download_path(&capture.directory, Path::new(path))?;
                        }
                        let mut record = record.clone();
                        if !sensitive {
                            if let Some(object) = record.as_object_mut() {
                                object.remove("filepath");
                                if let Some(url) = object.get_mut("url") {
                                    *url = json!(redact_journal_url(
                                        url.as_str().unwrap_or_default(),
                                        false
                                    ));
                                }
                            }
                        }
                        return Ok(
                            json!({"success":true,"topContext":top,"record":record,"dropped":dropped,"bytes":bytes,"sensitive":sensitive}),
                        );
                    }
                    if Instant::now() >= deadline {
                        return Err(DaemonError::new(408, "timeout", "download wait timed out"));
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
            "get" => {
                let navigation = required_str(payload, "navigation")?;
                let sensitive = payload
                    .get("include_sensitive")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let (_, _, _, events) = self.browser()?.download_journal_snapshot(&top);
                let mut record = normalize_downloads(&events, true)
                    .into_iter()
                    .find(|record| {
                        record.get("navigation").and_then(Value::as_str) == Some(&navigation)
                    })
                    .ok_or_else(|| {
                        not_found(format!("download {navigation:?} was not retained"))
                    })?;
                if let Some(path) = record.get("filepath").and_then(Value::as_str) {
                    let directory = self
                        .downloads
                        .get(&top)
                        .map(|capture| capture.directory.as_path())
                        .ok_or_else(|| internal("download directory is unavailable"))?;
                    let (size, digest) = bounded_download_file(directory, Path::new(path))?;
                    record["size"] = json!(size);
                    record["sha1"] = json!(digest);
                }
                if !sensitive {
                    if let Some(object) = record.as_object_mut() {
                        object.remove("filepath");
                        if let Some(url) = object.get_mut("url") {
                            *url =
                                json!(redact_journal_url(url.as_str().unwrap_or_default(), false));
                        }
                    }
                }
                Ok(json!({"success":true,"topContext":top,"record":record,"sensitive":sensitive}))
            }
            "clear" => {
                self.browser()?.clear_download_journal(&top);
                Ok(json!({"success":true,"topContext":top,"cleared":true}))
            }
            "stop" => {
                let (subscription, unknown_subscription, behavior, journal) = self
                    .downloads
                    .get(&top)
                    .map(|capture| {
                        (
                            capture.subscription.clone(),
                            capture.unknown_subscription,
                            capture.behavior,
                            capture.journal,
                        )
                    })
                    .unwrap_or((None, false, false, false));
                if unknown_subscription {
                    return self.fail_lifecycle(internal(
                        "download subscription id is unknown; cleanup cannot be completed",
                    ));
                }
                if let Some(subscription) = subscription {
                    if let Err(error) = self
                        .call(
                            "session.unsubscribe",
                            json!({"subscriptions":[subscription]}),
                        )
                        .await
                    {
                        if let Some(capture) = self.downloads.get_mut(&top) {
                            capture.poisoned = Some(error.message.clone());
                        }
                        return self.fail_lifecycle(error);
                    }
                    if let Some(capture) = self.downloads.get_mut(&top) {
                        capture.subscription = None;
                    }
                }
                if behavior {
                    if let Err(error) = self
                        .call(
                            "browser.setDownloadBehavior",
                            json!({"downloadBehavior":null}),
                        )
                        .await
                    {
                        if let Some(capture) = self.downloads.get_mut(&top) {
                            capture.poisoned = Some(error.message.clone());
                        }
                        return self.fail_lifecycle(error);
                    }
                    if let Some(capture) = self.downloads.get_mut(&top) {
                        capture.behavior = false;
                    }
                }
                if journal {
                    self.browser()?.stop_download_journal(&top);
                }
                if let Some(capture) = self.downloads.get_mut(&top) {
                    capture.journal = false;
                    capture.poisoned = None;
                }
                Ok(
                    json!({"success":true,"recording":false,"topContext":top,"historyRetained":true}),
                )
            }
            "deny" => {
                self.call(
                    "browser.setDownloadBehavior",
                    json!({"downloadBehavior":{"type":"denied"}}),
                )
                .await?;
                Ok(
                    json!({"success":true,"topContext":top,"mutation":true,"trustedInput":false,"behavior":"denied"}),
                )
            }
            "cancel" => {
                let download = required_str(payload, "download")?;
                let value=self.call("agentfox:browser.downloadCancel",json!({"download":download,"removePartialData":payload.get("remove_partial_data").and_then(Value::as_bool).unwrap_or(true)})).await?;
                Ok(
                    json!({"success":true,"topContext":top,"value":value,"mutation":true,"trustedInput":false}),
                )
            }
            _ => Err(bad_request(format!("Unknown download action: {action}"))),
        }
    }

    pub(super) async fn deep_storage(
        &self,
        area: &str,
        payload: &Value,
    ) -> Result<Value, DaemonError> {
        let action = payload
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("list");
        if action != "list" && action != "inspect" {
            return self.storage_mutation(area, action, payload).await;
        }
        let include_sensitive = payload
            .get("include_sensitive")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let default = |field| canonical_default("storage", field);
        let options = json!({
            "includeSensitive": include_sensitive,
            "includeBodies": payload.get("include_bodies").and_then(Value::as_bool).unwrap_or(false),
            "maxDatabases": payload.get("max_databases").and_then(json_u64).unwrap_or_else(||default("max_databases")),
            "maxStores": payload.get("max_stores").and_then(json_u64).unwrap_or_else(||default("max_stores")),
            "maxRecords": payload.get("max_records").and_then(json_u64).unwrap_or_else(||default("max_records")),
            "maxCaches": payload.get("max_caches").and_then(json_u64).unwrap_or_else(||default("max_caches")),
            "maxEntries": payload.get("max_entries").and_then(json_u64).unwrap_or_else(||default("max_entries")),
            "maxFiles": payload.get("max_files").and_then(json_u64).unwrap_or_else(||default("max_files")),
            "maxFileDepth": payload.get("max_file_depth").and_then(json_u64).unwrap_or_else(||default("max_file_depth")),
            "maxWorkers": payload.get("max_workers").and_then(json_u64).unwrap_or_else(||default("max_workers")),
            "maxBytes": payload.get("max_bytes").and_then(json_u64).unwrap_or_else(||default("max_bytes")),
            "maxItemBytes": payload.get("max_item_bytes").and_then(json_u64).unwrap_or_else(||default("max_item_bytes")),
        });
        let expression = format!(
            "({DEEP_STORAGE_SCRIPT})({})",
            serde_json::to_string(&options).map_err(|error| internal(error.to_string()))?
        );
        let explicit_contexts = payload
            .get("contexts")
            .and_then(Value::as_array)
            .map(|values| {
                values
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            });
        let all_frames = payload
            .get("all_frames")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut contexts = if all_frames {
            self.context_top
                .iter()
                .filter(|(_, top)| *top == &self.active_context)
                .map(|(context, _)| context.clone())
                .collect::<Vec<_>>()
        } else if let Some(values) = explicit_contexts {
            values
        } else if let Some(context) = payload.get("context").and_then(Value::as_str) {
            vec![context.into()]
        } else {
            vec![self.scope_context().into()]
        };
        contexts.sort();
        contexts.dedup();
        if contexts.is_empty() || contexts.len() > MAX_CONTEXTS {
            return Err(bad_request(
                "storage context selection must contain 1 through 256 contexts",
            ));
        }
        for context in &contexts {
            if self.context_top.get(context) != Some(&self.active_context) {
                return Err(bad_request(format!(
                    "Context {context:?} is outside the active tab"
                )));
            }
        }
        let multi =
            all_frames || payload.get("contexts").is_some() || payload.get("context").is_some();
        let mut result = if multi {
            let mut values = Vec::with_capacity(contexts.len());
            for context in &contexts {
                let origin = self
                    .eval_value_in(context, "location.origin", false)
                    .await?;
                let value = self
                    .storage_inspection_value(area, context, &expression, include_sensitive)
                    .await?;
                values.push(json!({"context":context,"origin":origin,"value":value}));
            }
            json!({"contexts":values})
        } else {
            self.storage_inspection_value(area, &contexts[0], &expression, include_sensitive)
                .await?
        };
        if area == "all" {
            let cookies = self.storage_cookies(include_sensitive).await?;
            if let Some(object) = result.as_object_mut() {
                object.insert("cookies".into(), cookies);
            }
        }
        let report = json!({
            "success": true,
            "area": area,
            "sensitive": include_sensitive,
            "value": result,
            "explicitSensitiveAccess": include_sensitive,
        });
        let size = serde_json::to_vec(&report)
            .map_err(|error| internal(format!("encode storage inspection: {error}")))?
            .len();
        if size > MAX_DEEP_INSPECT_BYTES {
            return Err(bad_request(
                "storage inspection exceeded 8 MiB; lower record/file/body bounds",
            ));
        }
        Ok(report)
    }

    pub(super) async fn storage_inspection_value(
        &self,
        area: &str,
        context: &str,
        expression: &str,
        include_sensitive: bool,
    ) -> Result<Value, DaemonError> {
        let mut result = self.eval_value_in(context, expression, true).await?;
        if matches!(area, "all" | "workers") {
            let clients = self
                .service_worker_clients(context, include_sensitive)
                .await?;
            if let Some(object) = result.as_object_mut() {
                object.insert("controlledClients".into(), clients);
            }
        }
        if area == "all" {
            let local = self
                .eval_value_in(
                    context,
                    "Object.fromEntries(Object.entries(localStorage))",
                    false,
                )
                .await?;
            let session = self
                .eval_value_in(
                    context,
                    "Object.fromEntries(Object.entries(sessionStorage))",
                    false,
                )
                .await?;
            if let Some(object) = result.as_object_mut() {
                object.insert(
                    "localStorage".into(),
                    if include_sensitive {
                        local
                    } else {
                        redact_storage_object(local)
                    },
                );
                object.insert(
                    "sessionStorage".into(),
                    if include_sensitive {
                        session
                    } else {
                        redact_storage_object(session)
                    },
                );
            }
        } else {
            let key = match area {
                "indexeddb" => "indexedDB",
                "cache" => "caches",
                "opfs" => "opfs",
                "workers" => "serviceWorkers",
                _ => unreachable!(),
            };
            result = json!({"support":result.get("support"),"quota":result.get("quota"),"persisted":result.get("persisted"),"bounds":result.get("bounds"),"controlledClients":result.get("controlledClients"),key:result.get(key)});
        }
        Ok(result)
    }

    pub(super) async fn service_worker_clients(
        &self,
        context: &str,
        include_sensitive: bool,
    ) -> Result<Value, DaemonError> {
        let origin = self
            .eval_value_in(context, "location.origin", false)
            .await?
            .as_str()
            .unwrap_or_default()
            .to_string();
        let realms = self.call("script.getRealms", json!({})).await?;
        let mut values = Vec::new();
        for realm in realms
            .get("realms")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|realm| realm.get("type").and_then(Value::as_str) == Some("service-worker"))
            .take(32)
        {
            let Some(id) = realm.get("realm").and_then(Value::as_str) else {
                continue;
            };
            let response=self.call("script.evaluate",json!({"expression":"(async()=>({scope:self.registration?.scope||null,clients:(await self.clients.matchAll({includeUncontrolled:false,type:'all'})).slice(0,64).map(client=>({id:client.id,type:client.type,url:client.url,frameType:client.frameType,visibilityState:client.visibilityState,focused:client.focused}))}))()","target":{"realm":id},"awaitPromise":true,"resultOwnership":"none"})).await;
            let mut value = match response.and_then(script_result) {
                Ok(value) => value,
                Err(error) => json!({"realm":id,"unavailable":error.message}),
            };
            if value
                .get("scope")
                .and_then(Value::as_str)
                .is_some_and(|scope| !scope.starts_with(&origin))
            {
                continue;
            }
            if !include_sensitive {
                if let Some(object) = value.as_object_mut() {
                    if let Some(scope) = object.get("scope").and_then(Value::as_str) {
                        object.insert("scope".into(), json!(redact_journal_url(scope, false)));
                    }
                    if let Some(clients) = object.get_mut("clients").and_then(Value::as_array_mut) {
                        for client in clients.iter_mut().filter_map(Value::as_object_mut) {
                            if client.contains_key("url") {
                                client.insert("url".into(), json!("<redacted>"));
                            }
                            if client.contains_key("id") {
                                client.insert("id".into(), json!("<redacted>"));
                            }
                        }
                    }
                }
            }
            values.push(value);
        }
        Ok(
            json!({"realms":values,"truncated":realms.get("realms").and_then(Value::as_array).is_some_and(|realms|realms.iter().filter(|realm|realm.get("type").and_then(Value::as_str)==Some("service-worker")).count()>32),"bounds":{"maxRealms":32,"maxClientsPerRealm":64}}),
        )
    }

    pub(super) async fn storage_cookies(
        &self,
        include_sensitive: bool,
    ) -> Result<Value, DaemonError> {
        let (cookies, _, _) = self.cookie_inventory(json!({}), Value::Null, 4096).await?;
        Ok(Value::Array(
            cookies
                .iter()
                .map(|cookie| {
                    let mut cookie = cookie_to_json(cookie);
                    if !include_sensitive {
                        if let Some(object) = cookie.as_object_mut() {
                            object.insert("value".into(), json!("<redacted>"));
                        }
                    }
                    cookie
                })
                .collect(),
        ))
    }

    pub(super) async fn storage_mutation(
        &self,
        area: &str,
        action: &str,
        payload: &Value,
    ) -> Result<Value, DaemonError> {
        ensure_json_limit(payload, 1024 * 1024, "storage mutation")?;
        let expression = match (area, action) {
            ("indexeddb", "delete-db") => {
                let database = js_string(payload, "database")?;
                format!("new Promise((resolve,reject)=>{{const r=indexedDB.deleteDatabase({database});r.onsuccess=()=>resolve(true);r.onerror=()=>reject(r.error);r.onblocked=()=>reject(new Error('database deletion blocked'))}})")
            }
            ("indexeddb", "clear") => {
                let database = js_string(payload, "database")?;
                let store = js_string(payload, "store")?;
                format!("new Promise((resolve,reject)=>{{const r=indexedDB.open({database});r.onerror=()=>reject(r.error);r.onsuccess=()=>{{const db=r.result,tx=db.transaction({store},'readwrite'),q=tx.objectStore({store}).clear();q.onsuccess=()=>resolve(true);q.onerror=()=>reject(q.error);tx.oncomplete=()=>db.close()}}}})")
            }
            ("indexeddb", "delete") => {
                let database = js_string(payload, "database")?;
                let store = js_string(payload, "store")?;
                let key = serde_json::to_string(
                    payload
                        .get("key")
                        .ok_or_else(|| bad_request("key is required"))?,
                )
                .map_err(|error| bad_request(error.to_string()))?;
                format!("new Promise((resolve,reject)=>{{const r=indexedDB.open({database});r.onerror=()=>reject(r.error);r.onsuccess=()=>{{const db=r.result,tx=db.transaction({store},'readwrite'),q=tx.objectStore({store}).delete({key});q.onsuccess=()=>resolve(true);q.onerror=()=>reject(q.error);tx.oncomplete=()=>db.close()}}}})")
            }
            ("indexeddb", "put") => {
                let database = js_string(payload, "database")?;
                let store = js_string(payload, "store")?;
                let value = payload
                    .get("record")
                    .ok_or_else(|| bad_request("record is required"))?;
                let value =
                    serde_json::to_string(value).map_err(|error| bad_request(error.to_string()))?;
                if value.len() > 1024 * 1024 {
                    return Err(bad_request("IndexedDB record is limited to 1 MiB"));
                }
                let key = payload
                    .get("key")
                    .map(|value| {
                        serde_json::to_string(value).map_err(|error| bad_request(error.to_string()))
                    })
                    .transpose()?;
                let put = key.map_or_else(
                    || format!("s.put({value})"),
                    |key| format!("s.put({value},{key})"),
                );
                format!("new Promise((resolve,reject)=>{{const r=indexedDB.open({database});r.onerror=()=>reject(r.error);r.onsuccess=()=>{{const db=r.result,tx=db.transaction({store},'readwrite'),s=tx.objectStore({store}),q={put};q.onsuccess=()=>resolve(q.result);q.onerror=()=>reject(q.error);tx.oncomplete=()=>db.close()}}}})")
            }
            ("cache", "delete-cache" | "clear") => {
                let name = js_string(payload, "name")?;
                format!("caches.delete({name})")
            }
            ("cache", "delete-entry") => {
                let name = js_string(payload, "name")?;
                let url = js_string(payload, "url")?;
                format!("caches.open({name}).then(c=>c.delete({url}))")
            }
            ("cache", "put") => {
                let name = js_string(payload, "name")?;
                let url = js_string(payload, "url")?;
                let body = js_string(payload, "body")?;
                let status = payload.get("status").and_then(json_u64)
                    .unwrap_or_else(|| canonical_default("storage", "status"))
                    .clamp(200, canonical_maximum("storage", "status"));
                format!("caches.open({name}).then(c=>c.put({url},new Response({body},{{status:{status}}}))).then(()=>true)")
            }
            ("opfs", "mkdir") => {
                let segments = opfs_segments(payload)?;
                format!("(async()=>{{let d=await navigator.storage.getDirectory();for(const n of {segments})d=await d.getDirectoryHandle(n,{{create:true}});return true}})()")
            }
            ("opfs", "move") => {
                let from = opfs_segments_for(payload, "from")?;
                let to = opfs_segments_for(payload, "to")?;
                format!("(async()=>{{const root=await navigator.storage.getDirectory(),a={from},b={to};let sourceDir=root;for(const n of a.slice(0,-1))sourceDir=await sourceDir.getDirectoryHandle(n);let destination=root;for(const n of b.slice(0,-1))destination=await destination.getDirectoryHandle(n,{{create:true}});let handle;try{{handle=await sourceDir.getFileHandle(a.at(-1))}}catch{{handle=await sourceDir.getDirectoryHandle(a.at(-1))}}if(typeof handle.move==='function'){{await handle.move(destination,b.at(-1));return true}}if(handle.kind!=='file')throw new Error('directory move is unavailable');const file=await handle.getFile(),target=await destination.getFileHandle(b.at(-1),{{create:true}}),w=await target.createWritable();await w.write(await file.arrayBuffer());await w.close();await sourceDir.removeEntry(a.at(-1));return true}})()")
            }
            ("all", "persist") => "Promise.race([navigator.storage.persist(),new Promise(resolve=>setTimeout(()=>resolve(false),1000))])".into(),
            ("opfs", "write") => {
                let segments = opfs_segments(payload)?;
                let content = js_string(payload, "content")?;
                format!("(async()=>{{let d=await navigator.storage.getDirectory();const p={segments};for(const n of p.slice(0,-1))d=await d.getDirectoryHandle(n,{{create:true}});const f=await d.getFileHandle(p.at(-1),{{create:true}}),w=await f.createWritable();await w.write({content});await w.close();return true}})()")
            }
            ("opfs", "read") => {
                let segments = opfs_segments(payload)?;
                format!("(async()=>{{let d=await navigator.storage.getDirectory();const p={segments};for(const n of p.slice(0,-1))d=await d.getDirectoryHandle(n);const f=await (await d.getFileHandle(p.at(-1))).getFile();if(f.size>1048576)throw new Error('OPFS read exceeds 1 MiB');return await f.text()}})()")
            }
            ("opfs", "delete") => {
                let segments = opfs_segments(payload)?;
                format!("(async()=>{{let d=await navigator.storage.getDirectory();const p={segments};for(const n of p.slice(0,-1))d=await d.getDirectoryHandle(n);await d.removeEntry(p.at(-1),{{recursive:true}});return true}})()")
            }
            ("workers", "unregister") => {
                let scope = js_string(payload, "scope")?;
                format!("navigator.serviceWorker.getRegistrations().then(async rs=>{{const r=rs.find(v=>v.scope==={scope});return r?await r.unregister():false}})")
            }
            ("workers", "update") => {
                let scope = js_string(payload, "scope")?;
                format!("navigator.serviceWorker.getRegistrations().then(async rs=>{{const r=rs.find(v=>v.scope==={scope});if(!r)return false;await r.update();return true}})")
            }
            _ => {
                return Err(bad_request(format!(
                    "Unsupported {area} storage action {action}"
                )))
            }
        };
        let context = payload
            .get("context")
            .and_then(Value::as_str)
            .unwrap_or_else(|| self.scope_context());
        if self.context_top.get(context) != Some(&self.active_context) {
            return Err(bad_request(format!(
                "Context {context:?} is outside the active tab"
            )));
        }
        let value = self.eval_value_in(context, &expression, true).await?;
        let report = json!({"success":true,"area":area,"action":action,"context":context,"value":value,"mutation":true,"trustedInput":false,"bounds":{"maxInputBytes":1024*1024,"maxOutputBytes":MAX_DEEP_INSPECT_BYTES}});
        ensure_json_limit(&report, MAX_DEEP_INSPECT_BYTES, "storage mutation result")?;
        Ok(report)
    }

    pub(super) async fn deep_inspect(&mut self, payload: &Value) -> Result<Value, DaemonError> {
        let include_sensitive = payload
            .get("include_sensitive")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let all_frames = payload
            .get("all_frames")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let page_nodes = payload
            .get("max_nodes")
            .and_then(json_u64)
            .unwrap_or(500)
            .clamp(1, MAX_DEEP_DOM_NODES as u64) as usize;
        let mut max_nodes = page_nodes;
        let depth = payload
            .get("depth")
            .and_then(json_u64)
            .unwrap_or(16)
            .clamp(1, MAX_DEEP_DOM_DEPTH as u64) as u8;
        let continuation_epoch = self
            .pages
            .get(&self.active_context)
            .map(|page| page.navigation_epoch)
            .unwrap_or_default();
        if let Some(token) = payload.get("continuation").and_then(Value::as_str) {
            let parts = token.split(':').collect::<Vec<_>>();
            if parts.len() != 5
                || parts[0] != "dom-v1"
                || parts[1].parse::<u64>().ok() != Some(continuation_epoch)
                || parts[3] != (if all_frames { "1" } else { "0" })
                || parts[4].parse::<u8>().ok() != Some(depth)
            {
                return Err(bad_request("DOM continuation is invalid or stale"));
            }
            let previous = parts[2]
                .parse::<usize>()
                .map_err(|_| bad_request("DOM continuation is invalid"))?;
            if previous >= MAX_DEEP_DOM_NODES {
                return Err(bad_request(
                    "DOM continuation reached the 2000-node hard limit",
                ));
            }
            max_nodes = previous.saturating_add(page_nodes).min(MAX_DEEP_DOM_NODES);
        }
        let mut contexts = if all_frames {
            let top = self.active_context.clone();
            self.context_top
                .iter()
                .filter(|(_, owner)| *owner == &top)
                .map(|(context, _)| context.clone())
                .collect::<Vec<_>>()
        } else {
            vec![self.scope_context().to_string()]
        };
        contexts.sort();
        if let Some(position) = contexts
            .iter()
            .position(|context| context == self.scope_context())
        {
            contexts.swap(0, position);
        }
        let mut reports = Vec::new();
        for context in contexts {
            let remote = self
                .call(
                    "script.evaluate",
                    json!({
                        "awaitPromise": false,
                        "expression": "document",
                        "resultOwnership": "none",
                        "serializationOptions": {
                            "includeShadowTree": "all",
                            "includeAgentFoxUAShadowTree": true,
                            "maxDomDepth": depth,
                            "maxObjectDepth": 1,
                        },
                        "target": internal_target(&context),
                    }),
                )
                .await?;
            if remote.get("type").and_then(Value::as_str) == Some("exception") {
                return Err(internal(format!("deep DOM serialization failed: {remote}")));
            }
            let realm = remote.get("realm").cloned().unwrap_or(Value::Null);
            let remote = remote
                .get("result")
                .ok_or_else(|| internal("deep DOM serialization returned no result"))?;
            let mut count = 0usize;
            let mut truncated = false;
            let mut handles = Vec::new();
            let mut tree = normalize_deep_node(
                remote,
                None,
                None,
                "document",
                include_sensitive,
                max_nodes,
                &mut count,
                &mut truncated,
                &mut handles,
            );
            link_deep_relationships(&mut tree);
            let refs = self.bind_deep_refs(&context, &handles, !truncated);
            apply_deep_refs(&mut tree, &refs);
            let details = self.deep_node_details(&context, &handles).await?;
            apply_deep_details(&mut tree, &details, include_sensitive);
            let url = self
                .pages
                .get(&context)
                .and_then(|page| page.url.clone())
                .unwrap_or_default();
            let origin = Url::parse(&url)
                .ok()
                .map(|value| value.origin().ascii_serialization())
                .unwrap_or_else(|| "null".into());
            let epoch = self
                .pages
                .get(&context)
                .map(|page| page.navigation_epoch)
                .unwrap_or_default();
            reports.push(json!({
                "context": context,
                "topContext": self.context_top.get(&context),
                "parentContext": self.context_parent.get(&context),
                "realm": realm,
                "origin": origin,
                "navigationEpoch": epoch,
                "url": if include_sensitive { url } else { redact_journal_url(&url, false) },
                "nodes": count,
                "truncated": truncated,
                "tree": tree,
            }));
        }
        link_frame_reports(&mut reports, &self.context_frame_index);
        let truncated = reports
            .iter()
            .any(|report| report.get("truncated").and_then(Value::as_bool) == Some(true));
        let continuation = if truncated && max_nodes < MAX_DEEP_DOM_NODES {
            json!(format!(
                "dom-v1:{continuation_epoch}:{max_nodes}:{}:{depth}",
                if all_frames { 1 } else { 0 }
            ))
        } else {
            Value::Null
        };
        let report = json!({
            "success": true,
            "sensitive": include_sensitive,
            "allFrames": all_frames,
            "contexts": reports,
            "truncated":truncated,
            "continuation":continuation,
            "continuationMode":"cumulative",
            "hardLimitReached":truncated&&max_nodes==MAX_DEEP_DOM_NODES,
            "bounds": {"maxNodesPerContext": max_nodes, "maxDepth": depth, "maxOutputBytes": MAX_DEEP_INSPECT_BYTES},
        });
        let size = serde_json::to_vec(&report)
            .map_err(|error| internal(format!("encode deep inspection: {error}")))?
            .len();
        if size > MAX_DEEP_INSPECT_BYTES {
            return Err(bad_request(
                "deep inspection exceeded 8 MiB; lower --max-nodes or --depth",
            ));
        }
        Ok(report)
    }

    pub(super) fn bind_deep_refs(
        &mut self,
        context: &str,
        handles: &[DeepNodeHandle],
        complete: bool,
    ) -> HashMap<String, String> {
        let old = std::mem::take(&mut self.pages.entry(context.to_string()).or_default().refs);
        let owner = self
            .context_top
            .get(context)
            .cloned()
            .unwrap_or_else(|| self.active_context.clone());
        let mut next_ref = self.pages.entry(owner.clone()).or_default().next_ref;
        let mut page_refs = if complete {
            old.iter()
                .filter(|(_, reference)| !reference.selector.is_empty())
                .map(|(id, reference)| (id.clone(), reference.clone()))
                .collect()
        } else {
            old.clone()
        };
        let mut graph_refs = HashMap::new();
        let mut used = HashSet::new();
        for handle in handles {
            let reused = used
                .insert(handle.fingerprint.clone())
                .then(|| {
                    old.iter()
                        .find(|(id, value)| id.starts_with('@') && value.fp == handle.fingerprint)
                        .map(|(id, _)| id.clone())
                })
                .flatten();
            let id = reused.unwrap_or_else(|| {
                next_ref += 1;
                format!("@e{next_ref}")
            });
            let value = ElementRef {
                selector: String::new(),
                shared_id: Some(handle.shared_id.clone()),
                fp: handle.fingerprint.clone(),
            };
            page_refs.insert(id.clone(), value.clone());
            page_refs.insert(id.trim_start_matches('@').to_string(), value);
            graph_refs.insert(handle.graph_id.clone(), id);
        }
        self.pages.entry(owner).or_default().next_ref = next_ref;
        self.pages.entry(context.to_string()).or_default().refs = page_refs;
        graph_refs
    }

    pub(super) async fn deep_node_details(
        &self,
        context: &str,
        handles: &[DeepNodeHandle],
    ) -> Result<HashMap<String, Value>, DaemonError> {
        if handles.is_empty() {
            return Ok(HashMap::new());
        }
        let arguments: Vec<Value> = handles
            .iter()
            .map(|handle| json!({"sharedId": handle.shared_id}))
            .collect();
        let result = self
            .call(
                "script.callFunction",
                json!({
                    "functionDeclaration": DEEP_DETAILS_FUNCTION,
                    "awaitPromise": false,
                    "arguments": arguments,
                    "resultOwnership": "none",
                    "target": internal_target(context),
                }),
            )
            .await?;
        let values = script_result(result)?;
        let values = values.as_array().cloned().unwrap_or_default();
        let mut details = HashMap::new();
        for (index, handle) in handles.iter().enumerate() {
            let details_value = match values.get(index) {
                Some(value) if value.is_object() && value.get("detailsUnavailable").is_none() => {
                    value.clone()
                }
                // Privileged UA-widget internals throw in the sandbox. Read their
                // geometry natively; dom.describe would scroll the page.
                Some(value) if value.get("detailsUnavailable").is_some() => self
                    .privileged_geometry(context, &handle.shared_id)
                    .await
                    .unwrap_or_else(|| json!({"detailsUnavailable":true})),
                _ => json!({"detailsUnavailable":true}),
            };
            details.insert(handle.graph_id.clone(), details_value);
        }
        Ok(details)
    }

    async fn privileged_geometry(&self, context: &str, shared_id: &str) -> Option<Value> {
        let result = self
            .call(
                "agentfox:dom.access",
                json!({
                    "context": context,
                    "sharedId": shared_id,
                    "action": "get",
                    "params": {"property": "geometry"},
                }),
            )
            .await
            .ok()?;
        let rect = result.get("value")?;
        let number = |key: &str| rect.get(key).and_then(Value::as_f64);
        let (x, y, width, height) = (
            number("x")?,
            number("y")?,
            number("width")?,
            number("height")?,
        );
        Some(json!({
            "box": {
                "x": x, "y": y, "width": width, "height": height,
                "top": y, "left": x, "right": x + width, "bottom": y + height,
            },
            "visible": width > 0.0 && height > 0.0,
            "detailsSource": "privileged-native-widget",
        }))
    }

    pub(super) async fn target_shared_id(&self, target: &str) -> Result<String, DaemonError> {
        if let Some(reference) = self.element_ref(target) {
            if let Some(shared_id) = reference.shared_id {
                return Ok(shared_id);
            }
            return self.locate_node(&reference.selector).await;
        }
        self.locate_node(target).await
    }

    pub(super) async fn dom_command(&mut self, payload: &Value) -> Result<Value, DaemonError> {
        ensure_json_limit(payload, 1024 * 1024, "DOM command")?;
        let action = required_str(payload, "action")?;
        let target = required_str(payload, "target")?;
        let shared_id = self.target_shared_id(&target).await?;
        if matches!(action.as_str(), "query" | "follow") {
            let function = if action == "query" {
                let selector = serde_json::to_string(&required_str(payload, "selector")?)
                    .map_err(|error| internal(error.to_string()))?;
                format!("e=>e.querySelector({selector})")
            } else {
                match required_str(payload, "relation")?.as_str() {
                    "parent" => "e=>e.parentNode".into(),
                    "host" => "e=>e.host||e.getRootNode()?.host||null".into(),
                    "shadow" => "e=>e.shadowRoot".into(),
                    "slot"=>"e=>e.assignedSlot".into(),
                    "assigned"=>{let index=payload.get("index").and_then(json_u64).unwrap_or(0);if index>=128{return Err(bad_request("assigned-node index must be below 128"));}format!("e=>e.assignedNodes?.({{flatten:true}})[{index}]||null")},
                    relation @ ("labelled-by"|"described-by"|"controls"|"owns")=>{let attribute=match relation{"labelled-by"=>"aria-labelledby","described-by"=>"aria-describedby","controls"=>"aria-controls",_=>"aria-owns"};format!("e=>{{const id=(e.getAttribute({attribute:?})||'').split(/\\s+/)[0];return id?e.ownerDocument.getElementById(id):null}}")},
                    _=>return Err(bad_request("DOM relation must be parent, host, shadow, slot, assigned, labelled-by, described-by, controls, or owns"))
                }
            };
            let remote = match self.node_remote_call(&shared_id, &function).await {
                Ok(value) => value,
                Err(primary) => {
                    let mut params = json!({"context":self.scope_context(),"sharedId":shared_id});
                    if action == "query" {
                        params["selector"] =
                            payload.get("selector").cloned().unwrap_or(Value::Null);
                    } else {
                        params["relation"] =
                            payload.get("relation").cloned().unwrap_or(Value::Null);
                        params["index"] = payload.get("index").cloned().unwrap_or(json!(0));
                    }
                    match self.call("agentfox:dom.resolve", params).await {
                        Ok(value) => value,
                        Err(_) => return Err(primary),
                    }
                }
            };
            let result = if let Some(id) = remote.get("sharedId").and_then(Value::as_str) {
                let fp = sha1_hex(format!("{target}:{function}"));
                let reference = self.bind_shared_ref(id.to_string(), fp);
                json!({"ref":reference,"sharedId":id,"node":remote.get("value")})
            } else {
                Value::Null
            };
            return Ok(
                json!({"success":true,"value":result,"mutation":false,"trustedInput":false,"target":target,"bounds":{"maxInputBytes":1024*1024,"maxOutputBytes":MAX_DEEP_INSPECT_BYTES}}),
            );
        }
        let string = |key: &str| -> Result<String, DaemonError> {
            let value = required_str(payload, key)?;
            if value.len() > 1024 * 1024 {
                return Err(bad_request(format!("DOM {key} is limited to 1 MiB")));
            }
            serde_json::to_string(&value).map_err(|error| internal(error.to_string()))
        };
        let value=match action.as_str(){
            "get" => {
                let property = payload.get("property").and_then(Value::as_str).unwrap_or("text");
                let function = match property {
                    "text" => Some("e=>e.textContent"),
                    "html" => Some("e=>e.innerHTML"),
                    "attributes" => Some("e=>Object.fromEntries([...e.attributes].map(a=>[a.name,a.value]))"),
                    "styles" => Some("e=>{const s=getComputedStyle(e);return Object.fromEntries([...s].map(k=>[k,s.getPropertyValue(k)]))}"),
                    "geometry" => Some("e=>{const r=e.getBoundingClientRect();return{x:r.x,y:r.y,width:r.width,height:r.height}}"),
                    "listeners" => Some("e=>({unsupported:'Event-listener metadata requires privileged inspection'})"),
                    name if valid_js_identifier(name) => None,
                    _ => return Err(bad_request("invalid DOM property name")),
                };
                if property == "value" {
                    self.node_value(&shared_id, None).await?
                } else if let Some(function) = function {
                    self.node_action(&shared_id, function, false, "get", payload).await?
                } else {
                    self.node_call_page(&shared_id, &format!("e=>e[{property:?}]"), false).await?
                }
            }
            "set-attribute"=>self.node_action(&shared_id,&format!("e=>e.setAttribute({},{})",string("name")?,string("value")?),false,"set-attribute",payload).await?,
            "remove-attribute"=>self.node_action(&shared_id,&format!("e=>e.removeAttribute({})",string("name")?),false,"remove-attribute",payload).await?,
            "set-value" => {
                self.node_value(&shared_id, Some(&string("value")?)).await?
            }
            "set-text"|"set-html"=>{let property=if action=="set-text" {"textContent"} else {"innerHTML"};self.node_action(&shared_id,&format!("e=>e.{property}={}",string(dom_text_field(&action).expect("matched DOM text action"))?),false,&action,payload).await?}
            "set-property"=>{let name=string("name")?;let value=payload.get("value").cloned().unwrap_or(Value::Null);let encoded=serde_json::to_string(&value).map_err(|error|bad_request(error.to_string()))?;if encoded.len()>1024*1024{return Err(bad_request("DOM property value is limited to 1 MiB"));}self.node_call_page(&shared_id,&format!("e=>e[{name}]={encoded}"),false).await?}
            "set-style"=>self.node_action(&shared_id,&format!("e=>e.style.setProperty({},{})",string("name")?,string("value")?),false,"set-style",payload).await?,
            "class"=>{let operation=required_str(payload,"operation")?;if !matches!(operation.as_str(),"add"|"remove"|"toggle"){return Err(bad_request("class operation must be add, remove, or toggle"));}self.node_action(&shared_id,&format!("e=>e.classList.{operation}({})",string("name")?),false,"class",payload).await?}
            "insert"=>{let position=payload.get("position").and_then(Value::as_str).map(str::to_string).unwrap_or_else(||canonical_string_default("dom",payload,"position"));if !matches!(position.as_str(),"beforebegin"|"afterbegin"|"beforeend"|"afterend"){return Err(bad_request("insert position is invalid"));}self.node_call(&shared_id,&format!("e=>e.insertAdjacentHTML({position:?},{})",string("html")?),false).await?}
            "move"|"clone"=>{let destination=self.target_shared_id(&required_str(payload,"destination")?).await?;let position=payload.get("position").and_then(Value::as_str).map(str::to_string).unwrap_or_else(||canonical_string_default("dom",payload,"position"));let expression=match (action.as_str(),position.as_str()){("move","append")=>"(e,d)=>d.append(e)",( "move","prepend")=>"(e,d)=>d.prepend(e)",( "move","before")=>"(e,d)=>d.before(e)",( "move","after")=>"(e,d)=>d.after(e)",( "clone","append")=>"(e,d)=>d.append(e.cloneNode(true))",("clone","prepend")=>"(e,d)=>d.prepend(e.cloneNode(true))",_=>return Err(bad_request("move/clone position must be append, prepend, before, or after"))};self.node_pair_call(&shared_id,&destination,expression,false).await?}
            "replace"=>{if let Some(source)=payload.get("source").and_then(Value::as_str){let source=self.target_shared_id(source).await?;self.node_pair_call(&shared_id,&source,"(e,s)=>e.replaceWith(s)",false).await?}else{self.node_call(&shared_id,&format!("e=>e.outerHTML={}",string("html")?),false).await?}}
            // Sandbox Xrays hide ObservableArray. Use the native accessors on the waived
            // root so page-patched prototypes and iterators never run.
            "adopt-style"=>self.node_call(&shared_id,&format!("e=>{{const r=e.nodeType===11?e:e.getRootNode(),d=Object.getOwnPropertyDescriptor(r instanceof ShadowRoot?ShadowRoot.prototype:Document.prototype,'adoptedStyleSheets'),w=r.wrappedJSObject||r,a=XPCNativeWrapper.unwrap(d.get.call(w)),l=[],s=new CSSStyleSheet();s.replaceSync({});for(let i=0;i<a.length;i++)l.push(a[i]);l.push(s);d.set.call(w,l);return l.length}}",string("css")?),false).await?,
            "remove"=>self.node_action(&shared_id,"e=>e.remove()",false,"remove",payload).await?,
            "call"=>{let method=required_str(payload,"method")?;if !valid_js_identifier(&method){return Err(bad_request("DOM method must be an identifier"));}let args=payload.get("args").cloned().unwrap_or_else(||json!([]));let encoded=serde_json::to_string(&args).map_err(|error|bad_request(error.to_string()))?;if !args.is_array()||encoded.len()>1024*1024{return Err(bad_request("DOM call args must be a JSON array no larger than 1 MiB"));}self.node_call_page(&shared_id,&format!("e=>e.{method}(...{encoded})"),true).await?}
            "dispatch"=>{let event=string("event")?;let detail=serde_json::to_string(payload.get("detail").unwrap_or(&Value::Null)).map_err(|error|bad_request(error.to_string()))?;self.node_action(&shared_id,&format!("e=>e.dispatchEvent(new CustomEvent({event},{{bubbles:true,composed:true,detail:{detail}}}))"),false,"dispatch",payload).await?}
            _=>return Err(bad_request(format!("Unknown DOM action: {action}"))),
        };
        let report = json!({"success":true,"value":value,"mutation":action!="get","trustedInput":false,"target":target,"bounds":{"maxInputBytes":1024*1024,"maxOutputBytes":MAX_DEEP_INSPECT_BYTES}});
        ensure_json_limit(&report, MAX_DEEP_INSPECT_BYTES, "DOM result")?;
        Ok(report)
    }
}
