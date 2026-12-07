use super::*;

impl BrowserState {
    pub(super) async fn console_command(
        &mut self,
        command: &str,
        payload: &Value,
    ) -> Result<Value, DaemonError> {
        let action = payload
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("list");
        let top = self.journal_top(payload);
        match action {
            "start" => {
                if self.console.get(&top).is_some_and(|capture| {
                    capture.subscription.is_some()
                        || capture.unknown_subscription
                        || capture.worker
                        || capture.journal
                }) {
                    return Err(conflict(
                        "console journal is already recording for this tab",
                    ));
                }
                let max_entries = payload
                    .get("max_entries")
                    .and_then(json_u64)
                    .unwrap_or_else(|| canonical_default(command, "max_entries"))
                    .clamp(1, canonical_maximum(command, "max_entries"))
                    as usize;
                self.browser()?.start_console_journal(&top, max_entries);
                let subscribed = self
                    .call(
                        "session.subscribe",
                        json!({
                            "contexts": [&top],
                            "events": [
                                "log.entryAdded",
                                "agentfox:browser.workerLogEntryAdded",
                                "script.realmCreated",
                                "script.realmDestroyed",
                                "browsingContext.contextCreated"
                            ]
                        }),
                    )
                    .await;
                let subscribed = match subscribed {
                    Ok(value) => value,
                    Err(error) => {
                        self.browser()?.stop_console_journal(&top);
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
                        return self.fail_unknown_console_start(
                            &top,
                            "console subscription returned no id",
                        );
                    }
                };
                if let Err(error) = self
                    .call(
                        "agentfox:browser.workerConsoleStart",
                        json!({"contexts":[&top],"maxEntries":max_entries}),
                    )
                    .await
                {
                    return self
                        .cleanup_console_start(&top, subscription, false, error)
                        .await;
                }
                self.console.insert(
                    top.clone(),
                    ConsoleCapture {
                        subscription: Some(subscription),
                        unknown_subscription: false,
                        worker: true,
                        journal: true,
                        poisoned: None,
                    },
                );
                Ok(
                    json!({"success": true, "topContext": top, "action": "start", "recording": true, "maxEntries": max_entries}),
                )
            }
            "status" => {
                let (recording, dropped, bytes, events) =
                    self.browser()?.console_journal_snapshot(&top);
                let workers = self
                    .call(
                        "agentfox:browser.workerConsoleHistory",
                        json!({"context":&top}),
                    )
                    .await?;
                let worker_entries = workers
                    .get("entries")
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len);
                let worker_dropped = workers
                    .get("dropped")
                    .and_then(Value::as_u64)
                    .unwrap_or_default();
                let worker_bytes = workers
                    .get("bytes")
                    .and_then(Value::as_u64)
                    .unwrap_or_default();
                Ok(
                    json!({"success":true,"topContext":top,"recording":recording,"entries":events.len()+worker_entries,"bytes":bytes as u64+worker_bytes,"dropped":dropped+worker_dropped,"workerHistory":true,"cleanupPending":self.console.get(&top).is_some_and(|capture|capture.poisoned.is_some()&&(capture.subscription.is_some()||capture.unknown_subscription||capture.worker||capture.journal)),"poisoned":self.console.get(&top).and_then(|capture|capture.poisoned.as_deref())}),
                )
            }
            "list" | "export" => {
                let include_sensitive = payload
                    .get("include_sensitive")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let errors_only = command == "errors"
                    || payload
                        .get("errors_only")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                let (_, mut dropped, actor_bytes, events) =
                    self.browser()?.console_journal_snapshot(&top);
                let workers = self
                    .call(
                        "agentfox:browser.workerConsoleHistory",
                        json!({"context":&top}),
                    )
                    .await?;
                dropped = dropped.saturating_add(
                    workers
                        .get("dropped")
                        .and_then(Value::as_u64)
                        .unwrap_or_default(),
                );
                let bytes = actor_bytes as u64
                    + workers
                        .get("bytes")
                        .and_then(Value::as_u64)
                        .unwrap_or_default();
                let mut normalized: Vec<Value> = events
                    .iter()
                    .filter_map(|event| normalize_console_event(event, include_sensitive))
                    .collect();
                let epoch = self
                    .pages
                    .get(&top)
                    .map(|page| page.navigation_epoch)
                    .unwrap_or_default();
                for entry in workers
                    .get("entries")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let worker_epoch = entry
                        .get("navigationEpoch")
                        .and_then(Value::as_u64)
                        .unwrap_or(epoch);
                    normalized.push(normalize_console_event(&json!({"params":entry,"agentfox":{"topContext":&top,"navigationEpoch":worker_epoch,"worker":true}}),include_sensitive).unwrap_or_else(||entry.clone()));
                }
                normalized.sort_by_key(|entry| {
                    entry
                        .get("timestamp")
                        .and_then(Value::as_u64)
                        .unwrap_or_default()
                });
                let offset = payload.get("offset").and_then(json_u64).unwrap_or(0) as usize;
                let limit = payload
                    .get("limit")
                    .and_then(json_u64)
                    .unwrap_or_else(|| canonical_default(command, "limit"))
                    .clamp(1, canonical_maximum(command, "limit"))
                    as usize;
                let all: Vec<Value> =
                    normalized
                        .into_iter()
                        .filter(|entry| {
                            (!errors_only
                                || entry.get("type").and_then(Value::as_str) == Some("javascript")
                                || entry.get("level").and_then(Value::as_str) == Some("error"))
                                && payload
                                    .get("navigation_epoch")
                                    .and_then(json_u64)
                                    .is_none_or(|value| {
                                        entry
                                            .get("routing")
                                            .and_then(|routing| routing.get("navigationEpoch"))
                                            .and_then(Value::as_u64)
                                            == Some(value)
                                    })
                                && payload.get("level").and_then(Value::as_str).is_none_or(
                                    |value| {
                                        entry.get("level").and_then(Value::as_str) == Some(value)
                                    },
                                )
                                && payload.get("realm").and_then(Value::as_str).is_none_or(
                                    |value| {
                                        entry
                                            .get("source")
                                            .and_then(|source| source.get("realm"))
                                            .and_then(Value::as_str)
                                            == Some(value)
                                    },
                                )
                                && payload
                                    .get("worker_type")
                                    .and_then(Value::as_str)
                                    .is_none_or(|value| {
                                        entry
                                            .get("source")
                                            .and_then(|source| source.get("workerType"))
                                            .and_then(Value::as_str)
                                            == Some(value)
                                    })
                        })
                        .collect();
                let total = all.len();
                let entries: Vec<Value> = all.into_iter().skip(offset).take(limit).collect();
                let continuation = if offset.saturating_add(entries.len()) < total {
                    json!({"offset":offset+entries.len(),"limit":limit})
                } else {
                    Value::Null
                };
                let report = json!({"success": true, "topContext": top, "sensitive": include_sensitive, "entries": entries,"truncated":!continuation.is_null()||dropped>0,"continuation":continuation,"bounds":{"totalEntries":total,"maxResultBytes":MAX_JOURNAL_RESULT_BYTES}, "journal": {"bytes": bytes, "dropped": dropped}});
                let encoded = serde_json::to_vec(&report)
                    .map_err(|error| internal(format!("encode console journal: {error}")))?;
                if encoded.len() > MAX_JOURNAL_RESULT_BYTES {
                    return Err(bad_request(
                        "console journal result exceeded 8 MiB; lower --limit",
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
                self.call("agentfox:browser.workerConsoleClear", json!({}))
                    .await?;
                self.browser()?.clear_console_journal(&top);
                Ok(json!({"success": true, "topContext": top, "action": "clear"}))
            }
            "stop" => {
                let capture = self
                    .console
                    .get(&top)
                    .ok_or_else(|| not_found("No console journal is recording for this tab"))?;
                let subscription = capture.subscription.clone();
                if capture.unknown_subscription {
                    return self.fail_lifecycle(internal(
                        "console subscription id is unknown; cleanup cannot be completed",
                    ));
                }
                if capture.worker {
                    if let Err(error) = self
                        .call(
                            "agentfox:browser.workerConsoleStop",
                            json!({"contexts":[&top]}),
                        )
                        .await
                    {
                        if let Some(capture) = self.console.get_mut(&top) {
                            capture.poisoned = Some(error.message.clone());
                        }
                        return self.fail_lifecycle(error);
                    }
                    if let Some(capture) = self.console.get_mut(&top) {
                        capture.worker = false;
                    }
                }
                if let Some(subscription) = subscription {
                    if let Err(error) = self
                        .call(
                            "session.unsubscribe",
                            json!({"subscriptions":[subscription]}),
                        )
                        .await
                    {
                        if let Some(capture) = self.console.get_mut(&top) {
                            capture.poisoned = Some(error.message.clone());
                        }
                        return self.fail_lifecycle(error);
                    }
                    if let Some(capture) = self.console.get_mut(&top) {
                        capture.subscription = None;
                    }
                }
                if self
                    .console
                    .get(&top)
                    .is_some_and(|capture| capture.journal)
                {
                    self.browser()?.stop_console_journal(&top);
                }
                self.console.remove(&top);
                Ok(
                    json!({"success": true, "topContext": top, "action": "stop", "historyRetained": true}),
                )
            }
            _ => Err(bad_request(format!("Unknown console action: {action}"))),
        }
    }

    pub(super) async fn runtime_command(&self, payload: &Value) -> Result<Value, DaemonError> {
        let action = payload
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("list");
        if action == "list" {
            let result = self.call("script.getRealms", json!({})).await?;
            let filter_type = payload.get("type").and_then(Value::as_str);
            let filter_context = payload.get("context").and_then(Value::as_str);
            let max = payload
                .get("limit")
                .and_then(json_u64)
                .unwrap_or_else(|| canonical_default("runtime", "limit"))
                .clamp(1, canonical_maximum("runtime", "limit")) as usize;
            let mut realms = result
                .get("realms")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            realms.retain(|realm| {
                filter_type
                    .is_none_or(|value| realm.get("type").and_then(Value::as_str) == Some(value))
                    && filter_context.is_none_or(|value| {
                        realm.get("context").and_then(Value::as_str) == Some(value)
                    })
            });
            let total = realms.len();
            realms.truncate(max);
            if !payload
                .get("include_sensitive")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                for realm in realms.iter_mut().filter_map(Value::as_object_mut) {
                    if let Some(origin) = realm.get("origin").and_then(Value::as_str) {
                        realm.insert("origin".into(), json!(redact_journal_url(origin, false)));
                    }
                }
            }
            return Ok(
                json!({"success":true,"realms":realms,"truncated":total>max,"dropped":total.saturating_sub(max),"bounds":{"maxRealms":512}}),
            );
        }
        ensure_json_limit(payload, 2 * 1024 * 1024, "runtime command")?;
        let target = if let Some(realm) = payload.get("realm").and_then(Value::as_str) {
            json!({"realm":realm})
        } else {
            let context = payload
                .get("context")
                .and_then(Value::as_str)
                .unwrap_or_else(|| self.scope_context());
            if self.context_top.get(context) != Some(&self.active_context) {
                return Err(bad_request(format!(
                    "Context {context:?} is outside the active tab"
                )));
            }
            // Explicit runtime execution defaults to the page global.
            json!({"context":context})
        };
        let ownership = payload
            .get("ownership")
            .and_then(Value::as_str)
            .unwrap_or("none");
        if !matches!(ownership, "none" | "root") {
            return Err(bad_request("runtime ownership must be none or root"));
        }
        match action {
            "evaluate" => {
                let expression = required_str(payload, "expression")?;
                let response=self.call("script.evaluate",json!({"expression":expression,"target":target,"awaitPromise":payload.get("await_promise").and_then(Value::as_bool).unwrap_or(true),"resultOwnership":ownership})).await?;
                ensure_json_limit(&response, MAX_DEEP_INSPECT_BYTES, "runtime result")?;
                let value = script_result(response.clone())?;
                Ok(
                    json!({"success":true,"value":value,"result":response.get("result"),"realm":response.get("realm"),"bounds":{"maxInputBytes":2*1024*1024,"maxOutputBytes":MAX_DEEP_INSPECT_BYTES}}),
                )
            }
            "call" => {
                let function = required_str(payload, "function")?;
                let args = payload
                    .get("args")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                if args.len() > 256 {
                    return Err(bad_request("runtime call is limited to 256 arguments"));
                }
                let arguments = args.iter().map(json_to_bidi_local).collect::<Vec<_>>();
                let response=self.call("script.callFunction",json!({"functionDeclaration":function,"arguments":arguments,"target":target,"awaitPromise":payload.get("await_promise").and_then(Value::as_bool).unwrap_or(true),"resultOwnership":ownership})).await?;
                ensure_json_limit(&response, MAX_DEEP_INSPECT_BYTES, "runtime result")?;
                let value = script_result(response.clone())?;
                Ok(
                    json!({"success":true,"value":value,"result":response.get("result"),"realm":response.get("realm"),"bounds":{"maxArguments":256,"maxInputBytes":2*1024*1024,"maxOutputBytes":MAX_DEEP_INSPECT_BYTES}}),
                )
            }
            "disown" => {
                let handles = payload
                    .get("handles")
                    .and_then(Value::as_array)
                    .ok_or_else(|| bad_request("runtime disown requires handles"))?;
                if handles.is_empty()
                    || handles.len() > 256
                    || !handles.iter().all(Value::is_string)
                {
                    return Err(bad_request(
                        "runtime disown requires 1 through 256 string handles",
                    ));
                }
                let value = self
                    .call("script.disown", json!({"handles":handles,"target":target}))
                    .await?;
                Ok(json!({"success":true,"value":value,"mutation":true,"trustedInput":false}))
            }
            _ => Err(bad_request(format!("Unknown runtime action: {action}"))),
        }
    }

    pub(super) async fn debuggee_status(&self) -> Result<Value, DaemonError> {
        let context = self.scope_context();
        let value = self
            .browser()?
            .call(
                "agentfox:debug.run",
                json!({"action":"debuggee-status","context":context}),
            )
            .await
            .map_err(browser_error)?;
        ensure_json_limit(&value, MAX_DEEP_INSPECT_BYTES, "debuggee status")?;
        Ok(json!({
            "success":true,
            "context":context,
            "value":value,
            "readOnly":true,
            "diagnosticCreatesDebugger":false,
            "trustedInput":false,
        }))
    }

    pub(super) async fn debug_command(&self, payload: &Value) -> Result<Value, DaemonError> {
        let context = payload
            .get("context")
            .and_then(Value::as_str)
            .unwrap_or_else(|| self.scope_context());
        if self.context_top.get(context) != Some(&self.active_context) {
            return Err(bad_request(format!(
                "Context {context:?} is outside the active tab"
            )));
        }
        let pipe = self
            .browser()?
            .control_connection()
            .map_err(browser_error)?;
        super::session::debug_command_on_connection(&pipe, context, payload).await
    }

    pub(super) async fn raw(&self, payload: &Value) -> Result<Value, DaemonError> {
        let method = required_str(payload, "method")?;
        if !method.contains('.') {
            return Err(bad_request("raw BiDi method must be a module.command name"));
        }
        let mut params = payload.get("params").cloned().unwrap_or_else(|| json!({}));
        if !params.is_object() {
            return Err(bad_request("raw BiDi params must be a JSON object"));
        }
        let context = self.scope_context();
        substitute_active_context(&mut params, context).map_err(bad_request)?;
        let result = self.call(&method, params).await?;
        Ok(json!({
            "success": true,
            "context": context,
            "explicitSensitiveAccess": true,
            "method": method,
            "pipe": true,
            "result": result,
        }))
    }
}
