use super::*;

impl BrowserState {
    pub(super) fn browser(&self) -> Result<&PersistentBidi, DaemonError> {
        self.browser
            .as_deref()
            .ok_or_else(|| internal("native BiDi session is closed"))
    }

    pub(super) fn fail_lifecycle<T>(&self, error: DaemonError) -> Result<T, DaemonError> {
        if let Some(browser) = self.browser.as_ref() {
            browser.disable(format!("lifecycle cleanup failed: {}", error.message));
        }
        Err(error)
    }

    pub(super) async fn call(&self, method: &str, params: Value) -> Result<Value, DaemonError> {
        #[cfg(all(test, target_os = "linux"))]
        if let Some(script) = self.scripted_bidi.as_ref() {
            return script.call(method).await.map_err(browser_error);
        }
        let (value, interrupted) = self
            .browser()?
            .call_until_event(method, params, &["browsingContext.userPromptOpened"])
            .await
            .map_err(browser_error)?;
        if interrupted {
            return Err(DaemonError::new(
                409,
                "user_prompt_open",
                "The command opened a user prompt; use `agentfox dialog status` and accept or dismiss it",
            ));
        }
        Ok(value)
    }

    pub(super) async fn call_with_cleanup(
        &self,
        method: &str,
        params: Value,
        cleanup_method: &str,
        cleanup_params: Value,
    ) -> Result<Value, DaemonError> {
        self.browser()?
            .call_with_cleanup(method, params, cleanup_method, cleanup_params)
            .await
            .map_err(browser_error)
    }

    pub(super) async fn call_with_cleanup_until_prompt(
        &self,
        method: &str,
        params: Value,
        cleanup_method: &str,
        cleanup_params: Value,
    ) -> Result<bool, DaemonError> {
        self.browser()?
            .call_with_cleanup_until_event(
                method,
                params,
                cleanup_method,
                cleanup_params,
                &["browsingContext.userPromptOpened"],
            )
            .await
            .map_err(browser_error)
    }

    pub(super) fn scope_context(&self) -> &str {
        self.active_frame
            .as_deref()
            .unwrap_or(self.active_context.as_str())
    }

    pub(super) async fn contexts(&self) -> Result<Vec<Value>, DaemonError> {
        let tree = self.call("browsingContext.getTree", json!({})).await?;
        let mut contexts = tree
            .get("contexts")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        contexts.sort_by(|left, right| {
            left.get("context")
                .and_then(Value::as_str)
                .cmp(&right.get("context").and_then(Value::as_str))
        });
        Ok(contexts)
    }

    pub(super) async fn refresh_active(&mut self) -> Result<(), DaemonError> {
        self.refresh_context_events().await?;
        let contexts = self.contexts().await?;
        if contexts.is_empty() {
            return Err(internal("BiDi returned no top-level browsing context"));
        }
        let top_ids: HashSet<String> = contexts
            .iter()
            .filter_map(|context| context.get("context").and_then(Value::as_str))
            .map(str::to_string)
            .collect();
        if !top_ids.contains(&self.active_context) {
            self.active_context = contexts[0]
                .get("context")
                .and_then(Value::as_str)
                .ok_or_else(|| internal("BiDi browsing context has no id"))?
                .to_string();
            self.active_frame = None;
        }

        let mut flat = Vec::new();
        flatten_contexts(&contexts, None, None, &mut flat)?;
        let ids: HashSet<_> = flat.iter().map(|context| context.id.clone()).collect();
        self.context_parent.clear();
        self.context_top.clear();
        self.context_frame_index.clear();
        for context in &flat {
            self.context_parent
                .insert(context.id.clone(), context.parent.clone());
            self.context_top
                .insert(context.id.clone(), context.top.clone());
            if let Some(index) = context.frame_index {
                self.context_frame_index.insert(context.id.clone(), index);
            }
            let page = self.pages.entry(context.id.clone()).or_default();
            if page.url.as_deref() != Some(context.url.as_str()) {
                if page.url.is_some() {
                    page.refs.clear();
                    page.viewport = None;
                }
                page.url = Some(context.url.clone());
            }
        }
        self.browser()?.update_journal_contexts(&self.context_top);
        self.labels.retain(|context, _| top_ids.contains(context));
        self.pages.retain(|context, _| ids.contains(context));
        self.prompts.retain(|context, _| ids.contains(context));
        if self
            .active_frame
            .as_ref()
            .is_some_and(|context| !ids.contains(context))
        {
            self.active_frame = None;
            return Err(not_found(
                "Selected frame no longer exists; select the frame again",
            ));
        }
        Ok(())
    }

    pub(super) async fn refresh_context_events(&mut self) -> Result<(), DaemonError> {
        for _ in 0..MAX_CONTEXTS {
            let event = self
                .browser()?
                .next_event_methods(
                    Duration::ZERO,
                    &[
                        "browsingContext.navigationCommitted",
                        "browsingContext.contextDestroyed",
                    ],
                )
                .await
                .map_err(browser_error)?;
            let Some(event) = event else { return Ok(()) };
            let Some(context) = event
                .get("params")
                .and_then(|params| params.get("context"))
                .and_then(Value::as_str)
            else {
                continue;
            };
            match event.get("method").and_then(Value::as_str) {
                Some("browsingContext.navigationCommitted") => {
                    if let Some(page) = self.pages.get_mut(context) {
                        page.refs.clear();
                        page.viewport = None;
                        page.navigation_epoch = page.navigation_epoch.saturating_add(1);
                    }
                }
                Some("browsingContext.contextDestroyed") => {
                    self.pages.remove(context);
                    self.prompts.remove(context);
                }
                _ => {}
            }
        }
        Err(internal(
            "too many queued browsing-context lifecycle events",
        ))
    }

    pub(super) async fn discard_link_navigation_events(&self) -> Result<(), DaemonError> {
        // Best-effort stale-event cleanup must never block the click it protects.
        for _ in 0..1024 {
            if self
                .browser()?
                .next_event_methods(
                    Duration::ZERO,
                    &[
                        "browsingContext.navigationStarted",
                        "browsingContext.navigationCommitted",
                        "browsingContext.load",
                        "browsingContext.downloadWillBegin",
                    ],
                )
                .await
                .map_err(browser_error)?
                .is_none()
            {
                break;
            }
        }
        Ok(())
    }

    pub(super) async fn settle_link_navigation(
        &mut self,
        context: &str,
        timeout: Duration,
    ) -> Result<(bool, Option<Value>), DaemonError> {
        let detection_deadline = Instant::now() + Duration::from_millis(500);
        let deadline = Instant::now() + timeout;
        let mut started = false;
        loop {
            let wait_until = if started {
                deadline
            } else {
                detection_deadline.min(deadline)
            };
            let wait = wait_until.saturating_duration_since(Instant::now());
            let event = self
                .browser()?
                .next_event_methods(
                    wait,
                    &[
                        "browsingContext.navigationStarted",
                        "browsingContext.navigationCommitted",
                        "browsingContext.load",
                        "browsingContext.downloadWillBegin",
                    ],
                )
                .await
                .map_err(browser_error)?;
            let Some(event) = event else {
                return Ok((started, None));
            };
            if event
                .get("params")
                .and_then(|params| params.get("context"))
                .and_then(Value::as_str)
                != Some(context)
            {
                continue;
            }
            match event.get("method").and_then(Value::as_str) {
                Some("browsingContext.navigationStarted") => started = true,
                Some("browsingContext.navigationCommitted") => {
                    started = true;
                    if let Some(page) = self.pages.get_mut(context) {
                        page.refs.clear();
                        page.viewport = None;
                        page.navigation_epoch = page.navigation_epoch.saturating_add(1);
                    }
                }
                Some("browsingContext.load") => {
                    self.refresh_active().await?;
                    return Ok((true, None));
                }
                Some("browsingContext.downloadWillBegin") => {
                    return Ok((false, event.get("params").cloned()));
                }
                _ => {}
            }
        }
    }

    pub(super) async fn reset_active_page(&mut self) {
        let top = self.active_context.clone();
        let contexts: Vec<_> = self
            .context_top
            .iter()
            .filter(|(_, owner)| *owner == &top)
            .map(|(context, _)| context.clone())
            .collect();
        for context in contexts {
            let _ = self
                .call("input.releaseActions", json!({"context": context}))
                .await;
            if let Some(page) = self.pages.get_mut(&context) {
                page.refs.clear();
                page.viewport = None;
                page.url = None;
            }
        }
        self.active_frame = None;
        self.prompts.retain(|context, _| {
            self.context_top
                .get(context)
                .is_none_or(|owner| owner != &top)
        });
    }

    pub(super) async fn open(&mut self, payload: &Value) -> Result<Value, DaemonError> {
        let observe = payload.get("observe").and_then(Value::as_object);
        let mut observers = Map::new();
        if observe
            .and_then(|value| value.get("network"))
            .and_then(Value::as_bool)
            == Some(true)
        {
            let status = match self.network_command(&json!({"action":"start"})).await {
                Ok(status) => status,
                Err(error) if error.code == "conflict" => {
                    self.network_command(&json!({"action":"status"})).await?
                }
                Err(error) => return Err(error),
            };
            observers.insert("network".into(), status);
        }
        let console = observe
            .and_then(|value| value.get("console"))
            .and_then(Value::as_bool)
            == Some(true);
        let errors = observe
            .and_then(|value| value.get("errors"))
            .and_then(Value::as_bool)
            == Some(true);
        if console || errors {
            let status = match self
                .console_command("console", &json!({"action":"start"}))
                .await
            {
                Ok(status) => status,
                Err(error) if error.code == "conflict" => {
                    self.console_command("console", &json!({"action":"status"}))
                        .await?
                }
                Err(error) => return Err(error),
            };
            if console {
                observers.insert("console".into(), status.clone());
            }
            if errors {
                observers.insert("errors".into(), status);
            }
        }

        let mut result = self.navigate(payload).await?;
        if !observers.is_empty() {
            result["observers"] = Value::Object(observers);
        }
        if let Some(kind) = payload
            .get("return")
            .and_then(|value| value.get("snapshot"))
            .and_then(Value::as_str)
        {
            result["observation"] = self
                .snapshot(&json!({"interactive":kind == "interactive"}))
                .await?;
        }
        Ok(result)
    }

    pub(super) async fn navigate(&mut self, payload: &Value) -> Result<Value, DaemonError> {
        let Some(url) = payload.get("url").and_then(Value::as_str) else {
            let url = self.eval_value("location.href", false).await?;
            return Ok(json!({"success": true, "url": url, "message": "Browser open"}));
        };
        let url = normalize_url(url);
        self.reset_active_page().await;
        self.call(
            "browsingContext.navigate",
            json!({"context": self.active_context, "url": url, "wait": "complete"}),
        )
        .await?;
        Ok(json!({"success": true, "url": url, "status": Value::Null}))
    }

    pub(super) async fn navigation(&mut self, action: &str) -> Result<Value, DaemonError> {
        self.reset_active_page().await;
        match action {
            "back" => {
                self.call(
                    "browsingContext.traverseHistory",
                    json!({"context": self.active_context, "delta": -1}),
                )
                .await?;
            }
            "forward" => {
                self.call(
                    "browsingContext.traverseHistory",
                    json!({"context": self.active_context, "delta": 1}),
                )
                .await?;
            }
            "reload" => {
                self.call(
                    "browsingContext.reload",
                    json!({"context": self.active_context, "wait": "complete"}),
                )
                .await?;
            }
            _ => return Err(bad_request(format!("Unknown navigation action: {action}"))),
        }
        let url = self.eval_value("location.href", false).await?;
        Ok(json!({"success": true, "url": url, "status": Value::Null}))
    }

    /// Evaluate code supplied by the caller against the site's actual JS state.
    pub(super) async fn eval_page_value(
        &self,
        expression: &str,
        await_promise: bool,
    ) -> Result<Value, DaemonError> {
        self.eval_at(
            json!({"context": self.scope_context()}),
            expression,
            await_promise,
        )
        .await
    }

    pub(super) async fn eval_value(
        &self,
        expression: &str,
        await_promise: bool,
    ) -> Result<Value, DaemonError> {
        self.eval_value_in(self.scope_context(), expression, await_promise)
            .await
    }

    pub(super) async fn eval_value_in(
        &self,
        context: &str,
        expression: &str,
        await_promise: bool,
    ) -> Result<Value, DaemonError> {
        self.eval_at(internal_target(context), expression, await_promise)
            .await
    }

    async fn eval_at(
        &self,
        target: Value,
        expression: &str,
        await_promise: bool,
    ) -> Result<Value, DaemonError> {
        let response = self
            .call(
                "script.evaluate",
                json!({
                    "awaitPromise": await_promise,
                    "expression": expression,
                    "resultOwnership": "none",
                    "target": target,
                }),
            )
            .await?;
        script_result(response)
    }

    pub(super) async fn node_call(
        &self,
        shared_id: &str,
        function: &str,
        await_promise: bool,
    ) -> Result<Value, DaemonError> {
        self.node_call_at(
            internal_target(self.scope_context()),
            shared_id,
            function,
            await_promise,
        )
        .await
    }

    /// A caller explicitly asked for a page-defined property or method.
    pub(super) async fn node_call_page(
        &self,
        shared_id: &str,
        function: &str,
        await_promise: bool,
    ) -> Result<Value, DaemonError> {
        self.node_call_at(
            json!({"context": self.scope_context()}),
            shared_id,
            function,
            await_promise,
        )
        .await
    }

    pub(super) async fn node_call_at(
        &self,
        target: Value,
        shared_id: &str,
        function: &str,
        await_promise: bool,
    ) -> Result<Value, DaemonError> {
        let result = self
            .call(
                "script.callFunction",
                json!({
                    "functionDeclaration": function,
                    "awaitPromise": await_promise,
                    "arguments": [{"sharedId": shared_id}],
                    "resultOwnership": "none",
                    "target": target,
                }),
            )
            .await?;
        script_result(result)
    }

    /// Standard control values must bypass site prototype hooks. A value on
    /// any other element is an explicit request for the site's JS property.
    pub(super) async fn node_value(
        &self,
        shared_id: &str,
        assignment: Option<&str>,
    ) -> Result<Value, DaemonError> {
        let property = assignment.map_or_else(
            || "e.value".to_string(),
            |value| format!("e.value = {value}"),
        );
        let native = format!(
            "e => (e instanceof HTMLInputElement || e instanceof HTMLTextAreaElement || e instanceof HTMLSelectElement) ? {{native:true,value:({property})}} : null"
        );
        let result = self.node_call(shared_id, &native, false).await?;
        if result.get("native").and_then(Value::as_bool) == Some(true) {
            return Ok(result.get("value").cloned().unwrap_or(Value::Null));
        }
        self.node_call_page(shared_id, &format!("e => ({property})"), false)
            .await
    }

    pub(super) async fn privileged_node_access(
        &self,
        shared_id: &str,
        action: &str,
        params: &Value,
    ) -> Result<Value, DaemonError> {
        let result=self.call("agentfox:dom.access",json!({"context":self.scope_context(),"sharedId":shared_id,"action":action,"params":params})).await?;
        Ok(result.get("value").cloned().unwrap_or(Value::Null))
    }

    pub(super) async fn node_action(
        &self,
        shared_id: &str,
        function: &str,
        await_promise: bool,
        action: &str,
        params: &Value,
    ) -> Result<Value, DaemonError> {
        match self.node_call(shared_id, function, await_promise).await {
            Ok(value) => Ok(value),
            Err(primary) => self
                .privileged_node_access(shared_id, action, params)
                .await
                .or(Err(primary)),
        }
    }

    pub(super) async fn node_pair_call(
        &self,
        first: &str,
        second: &str,
        function: &str,
        await_promise: bool,
    ) -> Result<Value, DaemonError> {
        let result=self.call("script.callFunction",json!({"functionDeclaration":function,"awaitPromise":await_promise,"arguments":[{"sharedId":first},{"sharedId":second}],"resultOwnership":"none","target":internal_target(self.scope_context())})).await?;
        script_result(result)
    }

    pub(super) async fn node_remote_call(
        &self,
        shared_id: &str,
        function: &str,
    ) -> Result<Value, DaemonError> {
        let result=self.call("script.callFunction",json!({"functionDeclaration":function,"awaitPromise":false,"arguments":[{"sharedId":shared_id}],"resultOwnership":"none","target":internal_target(self.scope_context())})).await?;
        if result.get("type").and_then(Value::as_str) == Some("exception") {
            return Err(DaemonError::new(
                400,
                "javascript_error",
                result
                    .get("exceptionDetails")
                    .cloned()
                    .unwrap_or(result)
                    .to_string(),
            ));
        }
        Ok(result.get("result").cloned().unwrap_or(Value::Null))
    }

    pub(super) fn bind_shared_ref(&mut self, shared_id: String, fingerprint: String) -> String {
        let context = self.scope_context().to_string();
        let page = self.pages.entry(context).or_default();
        page.next_ref = page.next_ref.saturating_add(1);
        let reference = format!("@e{}", page.next_ref);
        page.refs.insert(
            reference.clone(),
            ElementRef {
                selector: String::new(),
                shared_id: Some(shared_id),
                fp: fingerprint,
            },
        );
        reference
    }

    pub(super) fn element_ref(&self, value: &str) -> Option<ElementRef> {
        let trimmed = value.trim_start_matches('@');
        let digits = trimmed.strip_prefix('e')?;
        if digits.is_empty() || !digits.chars().all(|value| value.is_ascii_digit()) {
            return None;
        }
        self.pages
            .get(self.scope_context())
            .and_then(|page| {
                page.refs
                    .get(&format!("@{trimmed}"))
                    .or_else(|| page.refs.get(trimmed))
            })
            .cloned()
    }

    pub(super) async fn evaluate_command(&self, payload: &Value) -> Result<Value, DaemonError> {
        let expression = required_str(payload, "expression")?;
        let value = self.eval_page_value(&expression, true).await?;
        Ok(json!({"success": true, "result": value, "value": value}))
    }

    pub(super) async fn snapshot_context(
        &mut self,
        context: &str,
        options: &Value,
    ) -> Result<Value, DaemonError> {
        let expression = format!(
            "({SNAPSHOT_SCRIPT})({})",
            serde_json::to_string(options).map_err(|error| internal(error.to_string()))?
        );
        let mut snapshot = self.eval_value_in(context, &expression, false).await?;
        let elements = snapshot
            .get_mut("elements")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| internal("native snapshot returned no element list"))?;
        let (refs, rebound) = self.rebind_context(context, elements);
        if let Some(object) = snapshot.as_object_mut() {
            object.insert("success".into(), Value::Bool(true));
            object.insert("context".into(), json!(context));
            object.insert("selected".into(), json!(context == self.scope_context()));
            object.insert("refs".into(), json!(refs));
            object.insert("rebound".into(), json!(rebound));
        }
        Ok(snapshot)
    }

    pub(super) async fn snapshot(&mut self, payload: &Value) -> Result<Value, DaemonError> {
        self.refresh_active().await?;
        let options = json!({
            "interactive": payload.get("interactive").and_then(Value::as_bool).unwrap_or(false),
            "urls": payload.get("urls").and_then(Value::as_bool).unwrap_or(false),
            "compact": payload.get("compact").and_then(Value::as_bool).unwrap_or(false),
            "selector": payload.get("selector").and_then(Value::as_str),
        });
        let scope = self.scope_context().to_string();
        let mut snapshot = self.snapshot_context(&scope, &options).await?;
        let all_frames = payload
            .get("all_frames")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let top = self.active_context.clone();
        let mut contexts = self
            .context_top
            .iter()
            .filter(|(context, owner)| *owner == &top && *context != &scope)
            .map(|(context, _)| context.clone())
            .collect::<Vec<_>>();
        contexts.sort_by_key(|context| {
            self.context_frame_index
                .get(context)
                .copied()
                .unwrap_or(usize::MAX)
        });
        let mut frames = Vec::new();
        for context in contexts {
            let parent = self.context_parent.get(&context).and_then(Clone::clone);
            if !all_frames && parent.as_deref() != Some(scope.as_str()) {
                continue;
            }
            let mut frame = if all_frames {
                self.snapshot_context(&context, &options).await?
            } else {
                self.eval_value_in(
                    &context,
                    "({url:location.href,title:document.title,actionableCount:document.querySelectorAll('a[href],button,input,textarea,select,summary,iframe,[role],[tabindex]:not([tabindex=\"-1\"]),[contenteditable=\"true\"]').length})",
                    false,
                ).await?
            };
            let mut frame_path = vec![context.clone()];
            let mut ancestor = parent.clone();
            while let Some(current) = ancestor {
                if current == top {
                    break;
                }
                frame_path.push(current.clone());
                ancestor = self.context_parent.get(&current).and_then(Clone::clone);
            }
            frame_path.reverse();
            frame["context"] = json!(context);
            frame["parentContext"] = json!(parent);
            frame["frameIndex"] = json!(self.context_frame_index.get(&context));
            frame["framePath"] = json!(frame_path);
            frame["switch"] = json!(format!(
                "frame top; {}",
                frame_path
                    .iter()
                    .map(|id| format!("frame {id}"))
                    .collect::<Vec<_>>()
                    .join("; ")
            ));
            frames.push(frame);
        }
        snapshot["allFrames"] = json!(all_frames);
        snapshot["frames"] = json!(frames);
        if payload.get("deep").and_then(Value::as_bool) == Some(true) {
            let deep = self
                .deep_inspect(&json!({
                    "all_frames": all_frames,
                    "include_sensitive": true,
                    "max_nodes": 500,
                    "depth": 12,
                }))
                .await?;
            let mut shadow = Vec::new();
            if let Some(contexts) = deep.get("contexts").and_then(Value::as_array) {
                for report in contexts {
                    collect_shadow_snapshot_elements(
                        report.get("tree").unwrap_or(&Value::Null),
                        report
                            .get("context")
                            .and_then(Value::as_str)
                            .unwrap_or_default(),
                        &mut shadow,
                    );
                }
            }
            snapshot["shadowElements"] = json!(shadow);
        }
        if serde_json::to_vec(&snapshot)
            .map_err(|error| internal(error.to_string()))?
            .len()
            > MAX_SNAPSHOT_BYTES
        {
            return Err(internal("native snapshot exceeded 2 MiB"));
        }
        Ok(snapshot)
    }

    pub(super) fn rebind_context(
        &mut self,
        scope: &str,
        elements: &mut [Value],
    ) -> (HashMap<String, String>, Vec<String>) {
        let old = std::mem::take(&mut self.pages.entry(scope.to_string()).or_default().refs);
        let owner = self
            .context_top
            .get(scope)
            .cloned()
            .unwrap_or_else(|| self.active_context.clone());
        let mut next_ref = self.pages.entry(owner.clone()).or_default().next_ref;
        let mut page_refs = HashMap::new();
        let mut refs = HashMap::new();
        let mut used = HashSet::new();
        let mut rebound = Vec::new();
        for element in elements {
            let selector = element
                .get("selector")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let fp = element
                .get("fp")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let reused = (!fp.is_empty() && used.insert(fp.clone()))
                .then(|| {
                    old.iter()
                        .find(|(id, value)| id.starts_with('@') && value.fp == fp)
                        .map(|(id, _)| id.clone())
                })
                .flatten();
            let id = match reused {
                Some(id) => {
                    rebound.push(id.clone());
                    id
                }
                None => {
                    next_ref += 1;
                    format!("@e{next_ref}")
                }
            };
            if let Some(object) = element.as_object_mut() {
                object.insert("ref".into(), json!(id));
            }
            let value = ElementRef {
                selector: selector.clone(),
                shared_id: None,
                fp,
            };
            page_refs.insert(id.clone(), value.clone());
            page_refs.insert(id.trim_start_matches('@').to_string(), value);
            refs.insert(id, selector);
        }
        self.pages.entry(owner).or_default().next_ref = next_ref;
        self.pages.entry(scope.to_string()).or_default().refs = page_refs;
        (refs, rebound)
    }

    pub(super) fn resolve_selector(&self, selector: &str) -> Result<String, DaemonError> {
        let trimmed = selector.trim_start_matches('@');
        if let Some(digits) = trimmed.strip_prefix('e') {
            if !digits.is_empty() && digits.chars().all(|value| value.is_ascii_digit()) {
                return self
                    .pages
                    .get(self.scope_context())
                    .and_then(|page| {
                        page.refs
                            .get(&format!("@{trimmed}"))
                            .or_else(|| page.refs.get(trimmed))
                    })
                    .map(|value| value.selector.clone())
                    .ok_or_else(|| {
                        bad_request(format!(
                            "Unknown or stale ref @{trimmed}; run snapshot again before using refs"
                        ))
                    });
            }
        }
        Ok(selector.to_string())
    }

    pub(super) async fn read(&self) -> Result<Value, DaemonError> {
        let text = self
            .eval_value("document.body ? document.body.innerText : ''", false)
            .await?;
        Ok(json!({"success": true, "text": text}))
    }

    async fn document_content(&self, requested_html: bool) -> Result<Value, DaemonError> {
        let document = self
            .eval_value(
                "({contentType:document.contentType||'',text:document.querySelector('pre')?.textContent??document.body?.innerText??document.documentElement?.textContent??'',html:document.documentElement?.outerHTML??''})",
                false,
            )
            .await?;
        let content_type = document
            .get("contentType")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let mut text = document
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let html = document
            .get("html")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let html_document = content_type.contains("html") || content_type.contains("xhtml");
        let mut parsed = serde_json::from_str::<Value>(text.trim()).ok();
        if parsed.is_none() && content_type.contains("json") {
            let raw = self
                .eval_value(
                    "(async()=>{const tab=document.querySelector('#rawdata-tab');if(tab){tab.click();await new Promise(resolve=>setTimeout(resolve,0));}return document.querySelector('#rawdata-panel pre.data')?.textContent??''})()",
                    true,
                )
                .await?;
            if let Some(raw) = raw.as_str().filter(|value| !value.is_empty()) {
                text = raw.to_string();
                parsed = serde_json::from_str::<Value>(raw).ok();
            }
        }
        let (value, format) = if let Some(value) = parsed {
            (value, "json")
        } else if html_document {
            (json!(html), "html")
        } else {
            (json!(text), "text")
        };
        let mut response = json!({
            "success":true,
            "value":value,
            "format":format,
            "contentType":content_type,
        });
        if requested_html && !html_document {
            response["warning"] = json!(format!(
                "document content type {content_type:?} is not HTML; returned normalized {format} content instead"
            ));
        } else if format == "text" && content_type.contains("json") {
            response["warning"] = json!(
                "document reports JSON but its visible body could not be parsed; returned text"
            );
        }
        Ok(response)
    }

    pub(super) async fn get(&self, payload: &Value) -> Result<Value, DaemonError> {
        let kind = required_str(payload, "kind")?;
        if kind == "content" {
            return self.document_content(false).await;
        }
        if kind == "html" {
            let content_type = self.eval_value("document.contentType||''", false).await?;
            if content_type
                .as_str()
                .is_some_and(|value| !value.contains("html") && !value.contains("xhtml"))
            {
                return self.document_content(true).await;
            }
        }
        let mut value = match kind.as_str() {
            "title" => self.eval_value("document.title", false).await?,
            "url" => self.eval_value("location.href", false).await?,
            "viewport" => {
                self.eval_value(
                    "({width: innerWidth, height: innerHeight, scale: devicePixelRatio})",
                    false,
                )
                .await?
            }
            "scroll" => self.eval_value("({x: scrollX, y: scrollY})", false).await?,
            "value" => {
                let target = self
                    .target_shared_id(&required_str(payload, "selector")?)
                    .await?;
                self.node_value(&target, None).await?
            }
            "text" | "html" | "count" | "box" | "styles" | "attr" => {
                let requested = required_str(payload, "selector")?;
                if let Some(shared_id) = self
                    .element_ref(&requested)
                    .and_then(|reference| reference.shared_id)
                {
                    let function = match kind.as_str() {
                            "count" => "e => 1".to_string(),
                            "text" => "e => e.innerText ?? e.textContent".to_string(),
                            "html" => "e => e.innerHTML".to_string(),
                            "attr" => {
                                let attribute = serde_json::to_string(&required_str(payload, "attr")?)
                                    .map_err(|error| internal(error.to_string()))?;
                                format!("e => e.getAttribute({attribute})")
                            }
                            "box" => "e => {const r=e.getBoundingClientRect();return {x:r.x,y:r.y,width:r.width,height:r.height}}".to_string(),
                            "styles" => "e => {const s=getComputedStyle(e);return {display:s.display,visibility:s.visibility,opacity:s.opacity,color:s.color,backgroundColor:s.backgroundColor,fontSize:s.fontSize,fontFamily:s.fontFamily}}".to_string(),
                            _ => unreachable!(),
                        };
                    let property = match kind.as_str() {
                        "box" => "geometry",
                        value => value,
                    };
                    self.node_action(
                        &shared_id,
                        &function,
                        false,
                        "get",
                        &json!({"property":property,"attr":payload.get("attr")}),
                    )
                    .await?
                } else {
                    let selector = self.resolve_selector(&requested)?;
                    let selector = serde_json::to_string(&selector)
                        .map_err(|error| internal(format!("encode selector: {error}")))?;
                    let expression = match kind.as_str() {
                    "count" => format!("document.querySelectorAll({selector}).length"),
                    "text" => element_property(&selector, "innerText"),
                    "html" => element_property(&selector, "innerHTML"),
                    "attr" => {
                        let attribute = serde_json::to_string(&required_str(payload, "attr")?)
                            .map_err(|error| internal(error.to_string()))?;
                        format!("(() => {{ const e = document.querySelector({selector}); if (!e) throw new Error('selector did not match'); return e.getAttribute({attribute}); }})()")
                    }
                    "box" => format!("(() => {{ const e = document.querySelector({selector}); if (!e) throw new Error('selector did not match'); const r = e.getBoundingClientRect(); return {{x:r.x,y:r.y,width:r.width,height:r.height}}; }})()"),
                    "styles" => format!("(() => {{ const e = document.querySelector({selector}); if (!e) throw new Error('selector did not match'); const s = getComputedStyle(e); return {{display:s.display,visibility:s.visibility,opacity:s.opacity,color:s.color,backgroundColor:s.backgroundColor,fontSize:s.fontSize,fontFamily:s.fontFamily}}; }})()"),
                    _ => unreachable!(),
                };
                    self.eval_value(&expression, false).await?
                }
            }
            "cdp-url" => {
                return Err(unsupported(
                    "native-bidi-v2 uses inherited Firefox BiDi, not Chrome CDP",
                ))
            }
            _ => {
                return Err(unsupported(format!(
                    "get {kind:?} is not implemented for native-bidi-v2"
                )))
            }
        };
        let mut response = json!({"success": true, "value": value});
        if kind == "attr"
            && matches!(
                payload.get("attr").and_then(Value::as_str),
                Some("href" | "src")
            )
        {
            if let Some(raw) = value.as_str() {
                let base = self.eval_value("location.href", false).await?;
                if let Some(base) = base.as_str() {
                    if let Ok(resolved) = Url::parse(base).and_then(|url| url.join(raw)) {
                        response["rawValue"] = json!(raw);
                        value = json!(resolved.as_str());
                        response["value"] = value;
                    }
                }
            }
        }
        Ok(response)
    }
}
