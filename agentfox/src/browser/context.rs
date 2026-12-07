use super::*;

impl BrowserState {
    pub(super) async fn tab_resource(&mut self, payload: &Value) -> Result<Value, DaemonError> {
        let action = payload["action"].as_str().unwrap_or("status");
        if action == "list-discarded" {
            let discarded: Vec<_> = self.discarded_tabs.iter().map(|(resource, tab)| {
                json!({"resource":resource,"previousContext":tab.context,"label":tab.label})
            }).collect();
            return Ok(json!({"success":true,"discarded":discarded}));
        }
        let method = match action {
            "status" => "agentfox:resource.status",
            "get-policy" => "agentfox:resource.getPolicy",
            "set-policy" => "agentfox:resource.setPolicy",
            "clear-policy" => "agentfox:resource.clearPolicy",
            "freeze" => "agentfox:resource.freeze",
            "thaw" => "agentfox:resource.thaw",
            "discard" => "agentfox:resource.discard",
            "restore" => "agentfox:resource.restore",
            _ => return Err(bad_request("Unknown tab resource action")),
        };
        if let Some(resource) = payload["resource"].as_str() {
            if !self.discarded_tabs.contains_key(resource) {
                return Err(not_found(
                    "Unknown tab resource; use tab-resource list-discarded",
                ));
            }
            if action == "restore" {
                self.release_actions().await;
            }
            let mut result = match self.call(method, json!({"resource":resource})).await {
                Ok(result) => result,
                Err(error) if Self::missing_resource_handle(method, &error) => {
                    self.discarded_tabs.remove(resource);
                    return Err(not_found(
                        "Discarded tab was closed or is no longer available",
                    ));
                }
                Err(error) => return Err(error),
            };
            // Status also reconciles a tab restored outside this API.
            let context = result["context"].as_str();
            if action == "restore" || (context.is_some() && result["discarded"] == false) {
                let record = self.discarded_tabs.remove(resource);
                let context =
                    context.ok_or_else(|| internal("AgentFox returned no restored context"))?;
                if let Some(label) = record.and_then(|tab| tab.label) {
                    self.labels.insert(context.to_owned(), label);
                }
                if action == "restore" {
                    self.active_context = context.to_owned();
                    self.active_frame = None;
                }
            }
            result["success"] = json!(true);
            return Ok(result);
        }
        let contexts = self.contexts().await?;
        let target = payload["target"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| json_u64(&payload["target"]).map(|index| index.to_string()));
        let target = target.as_deref().unwrap_or(&self.active_context);
        let context = self
            .resolve_tab(target, &contexts)
            .ok_or_else(|| not_found(format!("Tab {target:?} does not exist; list tabs first")))?;
        if action == "discard" {
            if context == self.active_context {
                return Err(conflict("Select another tab before discarding this one"));
            }
            if self.discarded_tabs.len() >= MAX_CONTEXTS {
                return Err(conflict(
                    "Tab discard handle limit reached; restore an outstanding handle",
                ));
            }
            self.stop_discard_captures(&context).await?;
        }
        let mut params = json!({"context":context});
        if action == "set-policy" {
            params["policy"] = json!({"frozen":payload["frozen"]});
        }
        let mut result = self.call(method, params).await?;
        if action == "discard" {
            let resource = result["resource"]
                .as_str()
                .ok_or_else(|| internal("AgentFox returned no discard handle"))?;
            let label = self.labels.remove(&context);
            self.discarded_tabs.insert(
                resource.to_owned(),
                DiscardedTab {
                    context: context.clone(),
                    label,
                },
            );
            self.invalidate_tab_document(&context);
            self.network.remove(&context);
            self.network_shaping.remove(&context);
            self.console.remove(&context);
            self.downloads.remove(&context);
            let browser = self.browser()?;
            browser.clear_network_journal(&context);
            browser.clear_console_journal(&context);
            browser.clear_download_journal(&context);
        }
        result["success"] = json!(true);
        Ok(result)
    }

    fn missing_resource_handle(method: &str, error: &DaemonError) -> bool {
        // BiDi's wire error is serialized after the method by command_result.
        error
            .message
            .strip_prefix(&format!("BiDi {method}: "))
            .and_then(|packet| serde_json::from_str::<Value>(packet).ok())
            .is_some_and(|packet| packet["error"] == "no such handle")
    }

    async fn stop_discard_captures(&mut self, context: &str) -> Result<(), DaemonError> {
        if self.network.get(context).is_some_and(|capture| {
            capture.subscription.is_some()
                || capture.collector.is_some()
                || capture.streams
                || capture.unknown_subscription
                || capture.unknown_collector
                || capture.journal
        }) {
            self.network_command(&json!({"action":"stop","context":context,"retain_bodies":false}))
                .await?;
        }
        if self.console.contains_key(context) {
            self.console_command("console", &json!({"action":"stop","context":context}))
                .await?;
        }
        if self.downloads.contains_key(context) {
            self.download_command_for(context, &json!({"action":"stop"}))
                .await?;
        }
        Ok(())
    }

    fn invalidate_tab_document(&mut self, context: &str) {
        let mut destroyed: HashSet<_> = self
            .context_top
            .iter()
            .filter(|(_, top)| top.as_str() == context)
            .map(|(id, _)| id.clone())
            .collect();
        destroyed.insert(context.into());
        self.pages.retain(|id, _| !destroyed.contains(id));
        self.prompts.retain(|id, _| !destroyed.contains(id));
        self.context_top.retain(|id, _| !destroyed.contains(id));
        self.context_parent.retain(|id, _| !destroyed.contains(id));
        self.context_frame_index
            .retain(|id, _| !destroyed.contains(id));
    }

    pub(super) async fn list_tabs(&self) -> Result<Value, DaemonError> {
        let contexts = self.contexts().await?;
        let mut tabs = Vec::with_capacity(contexts.len());
        for context in contexts {
            let Some(id) = context.get("context").and_then(Value::as_str) else {
                continue;
            };
            let title = self
                .eval_value_in(id, "document.title", false)
                .await
                .unwrap_or(Value::String(String::new()));
            tabs.push(json!({
                "id": id,
                "label": self.labels.get(id),
                "active": id == self.active_context,
                "url": context.get("url").cloned().unwrap_or(Value::Null),
                "title": title,
            }));
        }
        Ok(json!({"success": true, "tabs": tabs}))
    }

    pub(super) async fn new_tab(&mut self, payload: &Value) -> Result<Value, DaemonError> {
        self.release_actions().await;
        let label = payload.get("label").and_then(Value::as_str);
        if let Some(label) = label {
            if self.labels.values().any(|existing| existing == label)
                || self
                    .discarded_tabs
                    .values()
                    .any(|tab| tab.label.as_deref() == Some(label))
            {
                return Err(conflict(format!("Tab label {label:?} already exists")));
            }
        }
        let created = self
            .call(
                "browsingContext.create",
                json!({"type": "tab", "background": false}),
            )
            .await?;
        let context = created
            .get("context")
            .and_then(Value::as_str)
            .ok_or_else(|| internal("browsingContext.create returned no context"))?
            .to_string();
        self.active_context = context.clone();
        self.active_frame = None;
        self.pages.entry(context.clone()).or_default();
        if let Some(label) = label {
            self.labels.insert(context.clone(), label.to_string());
        }
        if let Some(url) = payload.get("url").and_then(Value::as_str) {
            let url = normalize_url(url);
            self.call(
                "browsingContext.navigate",
                json!({"context": context, "url": url, "wait": "complete"}),
            )
            .await?;
        }
        let tabs = self.list_tabs().await?;
        let tab = tabs
            .get("tabs")
            .and_then(Value::as_array)
            .and_then(|tabs| {
                tabs.iter()
                    .find(|tab| tab.get("id") == Some(&json!(context)))
            })
            .cloned()
            .unwrap_or(Value::Null);
        Ok(json!({"success": true, "tab": tab}))
    }

    pub(super) fn resolve_tab(&self, target: &str, contexts: &[Value]) -> Option<String> {
        if contexts
            .iter()
            .any(|context| context.get("context").and_then(Value::as_str) == Some(target))
        {
            return Some(target.to_string());
        }
        if let Some(context) = self
            .labels
            .iter()
            .find_map(|(context, label)| (label == target).then(|| context.clone()))
        {
            return Some(context);
        }
        target.parse::<usize>().ok().and_then(|index| {
            contexts
                .get(index)
                .and_then(|context| context.get("context"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
    }

    pub(super) async fn switch_tab(&mut self, payload: &Value) -> Result<Value, DaemonError> {
        let target = required_str(payload, "target")?;
        let contexts = self.contexts().await?;
        let context = self
            .resolve_tab(&target, &contexts)
            .ok_or_else(|| not_found(format!("Tab {target:?} does not exist")))?;
        self.release_actions().await;
        self.call("browsingContext.activate", json!({"context": context}))
            .await?;
        self.active_context = context.clone();
        self.active_frame = None;
        let tabs = self.list_tabs().await?;
        let tab = tabs
            .get("tabs")
            .and_then(Value::as_array)
            .and_then(|tabs| {
                tabs.iter()
                    .find(|tab| tab.get("id") == Some(&json!(context)))
            })
            .cloned()
            .unwrap_or(Value::Null);
        Ok(json!({"success": true, "tab": tab}))
    }

    pub(super) async fn close_tab(&mut self, payload: &Value) -> Result<Value, DaemonError> {
        let contexts = self.contexts().await?;
        let target = payload
            .get("target")
            .and_then(Value::as_str)
            .unwrap_or(&self.active_context);
        let context = self
            .resolve_tab(target, &contexts)
            .ok_or_else(|| not_found(format!("Tab {target:?} does not exist")))?;
        if contexts.len() == 1 {
            let created = self
                .call(
                    "browsingContext.create",
                    json!({"type": "tab", "background": false}),
                )
                .await?;
            self.active_context = created
                .get("context")
                .and_then(Value::as_str)
                .ok_or_else(|| internal("browsingContext.create returned no context"))?
                .to_string();
            self.active_frame = None;
        }
        let _ = self
            .call("input.releaseActions", json!({"context": context}))
            .await;
        self.call("browsingContext.close", json!({"context": context}))
            .await?;
        if self.active_context == context {
            self.active_frame = None;
        }
        self.labels.remove(&context);
        self.discarded_tabs.retain(|_, tab| tab.context != context);
        self.invalidate_tab_document(&context);
        self.refresh_active().await?;
        Ok(json!({"success": true, "message": format!("Closed {context}")}))
    }

    pub(super) async fn set_frame(&mut self, payload: &Value) -> Result<Value, DaemonError> {
        let target = required_str(payload, "target")?;
        if target.is_empty() {
            return Err(bad_request("frame target must not be empty"));
        }
        match target.as_str() {
            "main" | "top" => {
                self.release_actions().await;
                self.active_frame = None;
                return Ok(json!({
                    "success": true,
                    "context": self.active_context,
                    "message": "Frame set to main",
                }));
            }
            "parent" => {
                let current = self.scope_context().to_string();
                if current == self.active_context {
                    return Ok(json!({
                        "success": true,
                        "context": self.active_context,
                        "message": "Frame set to main",
                    }));
                }
                let parent = self
                    .context_parent
                    .get(&current)
                    .and_then(Clone::clone)
                    .ok_or_else(|| not_found("Selected frame has no live parent"))?;
                self.release_actions().await;
                self.active_frame = (parent != self.active_context).then_some(parent.clone());
                return Ok(json!({
                    "success": true,
                    "context": parent,
                    "message": "Frame set to parent",
                }));
            }
            _ => {}
        }

        self.refresh_active().await?;
        let current = self.scope_context().to_string();
        let is_child = |parent: &Option<String>| parent.as_deref() == Some(current.as_str());
        let context = if self.context_parent.get(&target).is_some_and(is_child) {
            target.clone()
        } else {
            let selector = self.resolve_selector(&target)?;
            let id = match self.locate_node(&selector).await {
                Ok(id) => id,
                Err(_) => {
                    // Preserve names and URL fragments as convenience selectors
                    // without exposing the cross-origin WindowProxy to serialization.
                    let wanted = serde_json::to_string(&target)
                        .map_err(|error| internal(format!("encode frame target: {error}")))?;
                    let result = self
                        .call(
                            "script.evaluate",
                            json!({
                                "expression": format!(
                                    "[...document.querySelectorAll('iframe,frame')].find(e => e.name==={wanted} || e.id==={wanted} || e.src.includes({wanted}))"
                                ),
                                "target": internal_target(&current),
                                "awaitPromise": false,
                                "resultOwnership": "none",
                            }),
                        )
                        .await?;
                    result
                        .pointer("/result/sharedId")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .ok_or_else(|| not_found(format!("Frame {target:?} does not exist")))?
                }
            };
            let mut matched = None;
            for (child, _) in self
                .context_parent
                .iter()
                .filter(|(_, parent)| is_child(parent))
            {
                if self
                    .frame_container(&current, child)
                    .await
                    .is_ok_and(|node| node == id)
                {
                    matched = Some(child.clone());
                    break;
                }
            }
            matched.ok_or_else(|| not_found(format!("Frame {target:?} does not exist")))?
        };
        self.refresh_active().await?;
        if self
            .context_parent
            .get(&context)
            .and_then(Clone::clone)
            .as_deref()
            != Some(current.as_str())
        {
            return Err(not_found(format!(
                "Frame {target} is not a direct child of the selected context"
            )));
        }
        self.release_actions().await;
        self.active_frame = Some(context.clone());
        self.pages.entry(context.clone()).or_default();
        Ok(json!({
            "success": true,
            "context": context,
            "message": format!("Frame set to {target}"),
        }))
    }

    pub(super) async fn frame_container(
        &self,
        parent: &str,
        child: &str,
    ) -> Result<String, DaemonError> {
        let result = self
            .call(
                "browsingContext.locateNodes",
                json!({
                    "context": parent,
                    "locator": {"type":"context","value":{"context":child}},
                    "maxNodeCount": 1,
                }),
            )
            .await?;
        result
            .pointer("/nodes/0/sharedId")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| not_found("Child context has no live frame element"))
    }

    pub(super) async fn refresh_prompts(&mut self, mut wait: Duration) -> Result<(), DaemonError> {
        const EVENTS: &[&str] = &[
            "browsingContext.userPromptOpened",
            "browsingContext.userPromptClosed",
        ];
        for _ in 0..MAX_PROMPT_EVENTS {
            let mut event = self
                .browser()?
                .next_event_methods(Duration::ZERO, EVENTS)
                .await
                .map_err(browser_error)?;
            if event.is_none() && !wait.is_zero() && self.active_prompt().is_none() {
                event = self
                    .browser()?
                    .next_event_methods(wait, EVENTS)
                    .await
                    .map_err(browser_error)?;
                wait = Duration::ZERO;
            }
            let Some(event) = event else { return Ok(()) };
            let method = event.get("method").and_then(Value::as_str);
            let Some(params) = event.get("params") else {
                continue;
            };
            let Some(context) = params.get("context").and_then(Value::as_str) else {
                continue;
            };
            match method {
                Some("browsingContext.userPromptOpened") => {
                    if self.prompts.len() >= MAX_PROMPT_EVENTS
                        && !self.prompts.contains_key(context)
                    {
                        return Err(internal("too many pending user prompts"));
                    }
                    self.prompts.insert(
                        context.to_string(),
                        UserPrompt {
                            context: context.to_string(),
                            kind: params
                                .get("type")
                                .and_then(Value::as_str)
                                .unwrap_or("unknown")
                                .to_string(),
                            message: params
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                            default_value: params
                                .get("defaultValue")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                        },
                    );
                }
                Some("browsingContext.userPromptClosed") => {
                    self.prompts.remove(context);
                }
                _ => {}
            }
        }
        Err(internal("too many queued user-prompt events"))
    }

    pub(super) fn active_prompt(&self) -> Option<UserPrompt> {
        let scope = self.scope_context();
        self.prompts
            .get(scope)
            .or_else(|| self.prompts.get(&self.active_context))
            .or_else(|| {
                self.prompts.values().find(|prompt| {
                    self.context_top.get(&prompt.context) == Some(&self.active_context)
                })
            })
            .cloned()
    }

    pub(super) async fn dialog(&mut self, payload: &Value) -> Result<Value, DaemonError> {
        self.refresh_prompts(Duration::from_millis(100)).await?;
        let action = payload
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("status");
        let prompt = self.active_prompt();
        match action {
            "status" => match prompt {
                Some(prompt) => Ok(json!({
                    "success": true,
                    "open": true,
                    "context": prompt.context,
                    "type": prompt.kind,
                    "message": prompt.message,
                    "defaultValue": prompt.default_value,
                })),
                None => Ok(json!({"success": true, "open": false})),
            },
            "accept" | "dismiss" => {
                let prompt = prompt.ok_or_else(|| not_found("No dialog is currently open"))?;
                let mut params = json!({
                    "context": &prompt.context,
                    "accept": action == "accept",
                });
                if action == "accept" {
                    if let Some(text) = payload.get("text").and_then(Value::as_str) {
                        if text.len() > 16 * 1024 {
                            return Err(bad_request("dialog text is limited to 16 KiB"));
                        }
                        params["userText"] = json!(text);
                    }
                }
                self.call_with_cleanup(
                    "browsingContext.handleUserPrompt",
                    params,
                    "input.releaseActions",
                    json!({"context": &prompt.context}),
                )
                .await?;
                self.prompts.remove(&prompt.context);
                Ok(json!({"success": true}))
            }
            _ => Err(bad_request(format!("Unknown dialog action: {action}"))),
        }
    }
}
