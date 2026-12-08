use super::*;

#[derive(Clone, Copy)]
enum Reveal {
    EnabledTarget,
    AnyTarget,
}

impl Reveal {
    fn for_action(action: &str) -> Self {
        if matches!(action, "hover" | "scrollintoview") {
            Self::AnyTarget
        } else {
            Self::EnabledTarget
        }
    }

    fn script(self) -> String {
        let allow_disabled = matches!(self, Self::AnyTarget);
        format!("e => ({ELEMENT_POINT})(e, true, {allow_disabled})")
    }
}

const ELEMENT_POINT: &str = r#"
async (e, reveal, allowDisabled = false) => {
  if (!(e instanceof Element)) return {error:'not-found'};
  const style = getComputedStyle(e);
  const disabled = !!e.disabled || e.hasAttribute('disabled') || e.getAttribute('aria-disabled') === 'true';
  if (disabled && !allowDisabled && reveal) return {error:'disabled'};
  let r = e.getBoundingClientRect();
  if (r.width <= 0 || r.height <= 0 || style.display === 'none' ||
      style.visibility === 'hidden' || Number(style.opacity) === 0) return {error:'not-visible'};
  const scroll = async block => {
    e.scrollIntoView({block, inline:'nearest', behavior:'instant'});
    await new Promise(resolve => requestAnimationFrame(resolve));
    r = e.getBoundingClientRect();
  };
  const centerInView = () => r.left + r.width / 2 >= 0 && r.left + r.width / 2 < innerWidth &&
                             r.top + r.height / 2 >= 0 && r.top + r.height / 2 < innerHeight;
  if (reveal && !centerInView()) await scroll('nearest');
  const hitPoint = () => {
    const left = Math.max(0, r.left), right = Math.min(innerWidth, r.right);
    const top = Math.max(0, r.top), bottom = Math.min(innerHeight, r.bottom);
    if (right <= left || bottom <= top) return {error:'not-visible'};
    const x = Math.min(innerWidth - 1, Math.floor((left + right) / 2));
    const y = Math.min(innerHeight - 1, Math.floor((top + bottom) / 2));
    const root = e.getRootNode();
    const hit = (root.elementFromPoint ? root : document).elementFromPoint(x,y);
    return hit === e || e.contains(hit) ? {x, y} : {error:'occluded'};
  };
  let point = hitPoint();
  if (reveal && point.error === 'occluded') {
    await scroll('center');
    point = hitPoint();
  }
  if (point.error) return point;
  return {...point, checked:typeof e.checked === 'boolean' ? e.checked : e.hasAttribute('checked') || e.getAttribute('aria-checked') === 'true',
          disabled, editable:e.isContentEditable, tag:e.localName, type:e.type||'',
          viewportWidth:innerWidth, viewportHeight:innerHeight};
}
"#;

// Track the selected scroll chain as well as the document: an event can
// scroll a nested container or chain to an ancestor at its boundary.
/// Waits for a combobox's parent-process dropdown after the opening click.
/// Listboxes and selects that stay closed return false straight away.
const SELECT_DROPDOWN_OPEN: &str = r#"
async e => {
  const start = performance.now();
  while (!e.matches(':open') && performance.now() - start < 1000) {
    await new Promise(resolve => setTimeout(resolve, 16));
  }
  return e.matches(':open');
}
"#;

/// The parent commits a dropdown choice to content asynchronously; wait for the
/// requested option, or briefly after the dropdown closed without it.
const SELECT_DROPDOWN_COMMIT: &str = r#"
async (e, wanted) => {
  const start = performance.now();
  let closed = null;
  for (;;) {
    const o = e.selectedOptions[0];
    const now = performance.now();
    if (!e.matches(':open')) closed ??= now;
    if ((o && (o.value === wanted || o.label === wanted || o.text === wanted)) ||
        now - start > 1500 || (closed !== null && now - closed > 150)) return;
    await new Promise(resolve => setTimeout(resolve, 16));
  }
}
"#;

/// The parent shows the dropdown after content asks for it; keys sent before
/// the popup exists would reach the (ignoring) content select instead.
const SELECT_DROPDOWN_MIN_PAUSE_MS: u64 = 50;

const SCROLL_OFFSETS: &str = r#"
async (node, settle) => {
  const targets = [];
  for (let e = node; e && targets.length < 32; e = e.assignedSlot || e.parentElement || e.getRootNode().host) {
    if (e === document.scrollingElement) continue;
    const style = getComputedStyle(e);
    if ((e.scrollWidth > e.clientWidth && /^(auto|scroll|overlay)$/.test(style.overflowX)) ||
        (e.scrollHeight > e.clientHeight && /^(auto|scroll|overlay)$/.test(style.overflowY))) targets.push(e);
  }
  const read = () => {
    const viewport = {x: scrollX, y: scrollY};
    const chain = targets.map(e => ({x: e.scrollLeft, y: e.scrollTop}));
    return {viewport, target: chain[0] ?? viewport, chain};
  };
  let value = read();
  if (!settle) return value;
  const start = performance.now();
  let stable = start;
  // Do not assume the content acknowledgement means APZ has painted yet.
  while (performance.now() - start < 950) {
    await new Promise(resolve => setTimeout(resolve, 32));
    const next = read();
    const now = performance.now();
    if (JSON.stringify(next) !== JSON.stringify(value)) stable = now;
    value = next;
    if (now - stable >= 160) break;
  }
  return value;
}
"#;

fn scroll_offset_delta(before: &Value, after: &Value, axis: &str) -> f64 {
    let total = |value: &Value| {
        value["viewport"][axis].as_f64().unwrap_or_default()
            + value["chain"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|item| item[axis].as_f64())
                .sum::<f64>()
    };
    total(after) - total(before)
}

pub(super) fn next_notch_batch(remaining: f64, observed: f64, count: u64) -> u64 {
    if observed <= 0.0 || count == 0 {
        return 0;
    }
    (remaining / (observed / count as f64)).round().max(0.0) as u64
}

const START_CLICK_OBSERVATION: &str = r#"(() => {
  const key = Symbol.for('agentfox.clickObservation');
  globalThis[key]?.finish();
  const changed = new Set();
  const add = records => {
    for (const {target} of records) {
      if (changed.size >= 20) break;
      const el = target.nodeType === 1 ? target : target.parentElement;
      if (el) changed.add(el);
    }
  };
  const observer = new MutationObserver(add);
  const finish = () => {
    clearTimeout(expiry);
    add(observer.takeRecords());
    observer.disconnect();
    delete globalThis[key];
    return [...changed].map(el => ({
      selector: el.id ? '#' + CSS.escape(el.id) : el.localName,
      text: (el.textContent ?? '').slice(0, 1024).replace(/\s+/g, ' ').trim().slice(0, 240),
      value: 'value' in el ? el.value : undefined,
      checked: 'checked' in el ? !!el.checked : undefined
    }));
  };
  // Also disconnect if the request fails, opens a prompt, or is cancelled.
  const expiry = setTimeout(finish, 35000);
  observer.observe(document, {
    subtree:true, childList:true, characterData:true, attributes:true,
    attributeFilter:['value','checked','aria-checked','aria-expanded','hidden']
  });
  globalThis[key] = {finish};
})()"#;

impl BrowserState {
    async fn element_point(
        &self,
        selector: &str,
        reveal: Reveal,
    ) -> Result<ElementPoint, DaemonError> {
        let selector = serde_json::to_string(selector)
            .map_err(|error| internal(format!("encode selector: {error}")))?;
        let function = reveal.script();
        let value = self
            .eval_value(
                &format!("({function})(document.querySelector({selector}))"),
                true,
            )
            .await?;
        parse_element_point(&value)
    }

    async fn element_point_shared(
        &self,
        shared_id: &str,
        reveal: Reveal,
    ) -> Result<ElementPoint, DaemonError> {
        let primary = self.node_call(shared_id, &reveal.script(), true).await;
        if let Ok(value) = &primary {
            if value.get("error").and_then(Value::as_str) != Some("not-found") {
                return parse_element_point(value);
            }
        }
        if let Ok(value) = self
            .call(
                "agentfox:dom.describe",
                json!({"context":self.scope_context(),"sharedId":shared_id}),
            )
            .await
        {
            if value.get("error").is_none() {
                return parse_element_point(&value);
            }
        }
        parse_element_point(&primary?)
    }

    fn remember_cursor(&mut self, position: (i64, i64), frame_origin: (i64, i64)) {
        self.pages
            .entry(self.active_context.clone())
            .or_default()
            .cursor = Some((
            position.0.saturating_add(frame_origin.0),
            position.1.saturating_add(frame_origin.1),
        ));
    }

    async fn pointer_origin(&self) -> Result<(i64, i64), DaemonError> {
        let mut scope = self.scope_context();
        let mut offset = (0_i64, 0_i64);
        while let Some(parent) = self.context_parent.get(scope).and_then(Option::as_deref) {
            let id = self.frame_container(parent, scope).await?;
            let origin = self
                .node_call_at(
                    internal_target(parent),
                    &id,
                    "e => {const r=e.getBoundingClientRect();return [Math.round(r.left+e.clientLeft),Math.round(r.top+e.clientTop)]}",
                    false,
                )
                .await?;
            offset.0 = offset
                .0
                .saturating_add(origin[0].as_i64().unwrap_or_default());
            offset.1 = offset
                .1
                .saturating_add(origin[1].as_i64().unwrap_or_default());
            scope = parent;
        }
        Ok(offset)
    }

    fn pointer_moves(
        &mut self,
        end: (i64, i64),
        origin: (i64, i64),
    ) -> Result<Vec<Value>, DaemonError> {
        let viewport = self
            .pages
            .get(self.scope_context())
            .and_then(|page| page.viewport);
        if end.0 < 0 || end.1 < 0 || viewport.is_some_and(|(w, h)| end.0 >= w || end.1 >= h) {
            return Err(bad_request("Pointer target is outside the viewport"));
        }
        let (w, h) = viewport.unwrap_or((i64::MAX, i64::MAX));
        let start = self
            .pages
            .get(&self.active_context)
            .and_then(|page| page.cursor)
            .map_or_else(
                || {
                    (
                        end.0.saturating_sub(84),
                        end.1.saturating_add(if end.1 < 60 { 64 } else { -64 }),
                    )
                },
                |(x, y)| (x.saturating_sub(origin.0), y.saturating_sub(origin.1)),
            );
        let start = (start.0.clamp(0, w - 1), start.1.clamp(0, h - 1));
        Ok(self
            .entropy
            .pointer_moves(start, end, humanize_limit()?, viewport))
    }

    fn pack_pointer_samples(&self, actions: &mut Vec<Value>, points: usize) {
        if points < 2 || !self.browser.as_deref().is_some_and(PersistentBidi::is_pipe) {
            return;
        }
        // The initial run consists solely of 8 ms pauses and absolute moves.
        // Give it to Gecko as one tick, before any button or hover pause.
        let samples: Vec<_> = actions
            .drain(..2 * points)
            .filter(|action| action["type"] == "pointerMove")
            .map(|action| json!([action["x"], action["y"]]))
            .collect();
        let end = &samples[points - 1];
        actions.insert(
            0,
            json!({
                "type":"pointerMove","origin":"viewport","x":end[0],"y":end[1],
                "duration":points as u64 * POINTER_POLL_MS,"agentfox:samples":samples
            }),
        );
    }

    pub(super) async fn release_actions(&self) {
        let _ = self
            .call(
                "input.releaseActions",
                json!({"context": self.scope_context()}),
            )
            .await;
    }

    pub(super) async fn perform_actions(
        &self,
        actions: Value,
        release: bool,
    ) -> Result<(), DaemonError> {
        let context = self.scope_context();
        let params = json!({"context": context, "actions": actions});
        if release {
            self.call_with_cleanup_until_prompt(
                "input.performActions",
                params,
                "input.releaseActions",
                json!({"context": context}),
            )
            .await?;
        } else {
            self.call("input.performActions", params).await?;
        }
        Ok(())
    }

    pub(super) async fn pointer_action(
        &mut self,
        end: (i64, i64),
        kind: &str,
    ) -> Result<usize, DaemonError> {
        let origin = self.pointer_origin().await?;
        let mut actions = self.pointer_moves(end, origin)?;
        let points = actions
            .iter()
            .filter(|action| action["type"] == "pointerMove")
            .count();
        self.pack_pointer_samples(&mut actions, points);
        match kind {
            "hover" | "move" => {}
            "click" | "dblclick" => {
                let limit = humanize_limit()?.map_or(0, |limit| {
                    u64::try_from(limit.as_millis()).unwrap_or(u64::MAX)
                });
                for index in 0..if kind == "dblclick" { 2 } else { 1 } {
                    let hover = self
                        .entropy
                        .skewed_delay(if index == 0 { 26 } else { 42 }, 70)
                        .min(limit);
                    if hover > 0 {
                        actions.push(json!({"type":"pause","duration":hover}));
                    }
                    actions.push(json!({"type":"pointerDown","button":0}));
                    let dwell = self.entropy.skewed_delay(27, 53).min(limit);
                    if dwell > 0 {
                        actions.push(json!({"type":"pause","duration":dwell}));
                    }
                    actions.push(json!({"type":"pointerUp","button":0}));
                }
            }
            _ => return Err(bad_request(format!("Unknown pointer action: {kind}"))),
        }
        self.perform_actions(
            json!([{
                "type": "pointer",
                "id": "agentfox-mouse",
                "parameters": {"pointerType": "mouse"},
                "actions": actions,
            }]),
            matches!(kind, "click" | "dblclick"),
        )
        .await?;
        self.remember_cursor(end, origin);
        Ok(points)
    }

    pub(super) fn key_timing(&mut self, actions: Vec<Value>) -> Result<Vec<Value>, DaemonError> {
        let Some(limit) = humanize_limit()? else {
            return Ok(actions);
        };
        let maximum = u64::try_from(limit.as_millis()).unwrap_or(u64::MAX);
        let mut timed = Vec::with_capacity(actions.len() * 2);
        for action in actions {
            let key_down = action.get("type").and_then(Value::as_str) == Some("keyDown");
            timed.push(action);
            if key_down && maximum > 0 {
                timed.push(
                    json!({"type":"pause","duration":self.entropy.skewed_delay(16, 52).min(maximum)}),
                );
            }
        }
        Ok(timed)
    }

    /// In pipe mode the click opens the real parent-process dropdown, which
    /// then owns the keyboard like it does for a person.
    async fn await_select_dropdown(&mut self, opened: Value) -> Result<bool, DaemonError> {
        if opened.as_bool() != Some(true) {
            return Ok(false);
        }
        let pause = match humanize_limit()? {
            Some(limit) => self
                .entropy
                .skewed_delay(140, 180)
                .min(u64::try_from(limit.as_millis()).unwrap_or(u64::MAX))
                .max(SELECT_DROPDOWN_MIN_PAUSE_MS),
            None => SELECT_DROPDOWN_MIN_PAUSE_MS,
        };
        tokio::time::sleep(Duration::from_millis(pause)).await;
        Ok(true)
    }

    pub(super) async fn keyboard_actions(
        &mut self,
        actions: Vec<Value>,
    ) -> Result<(), DaemonError> {
        self.release_actions().await;
        self.perform_actions(
            json!([{"type": "key", "id": "agentfox-keyboard", "actions": actions}]),
            true,
        )
        .await
    }

    pub(super) async fn type_text(
        &mut self,
        text: &str,
        clear: bool,
        explicit_delay: Option<u64>,
    ) -> Result<(), DaemonError> {
        let actions = self
            .entropy
            .type_actions(text, clear, explicit_delay, humanize_limit()?)?;
        self.keyboard_actions(actions).await
    }

    pub(super) fn ensure_text_target(point: &ElementPoint) -> Result<(), DaemonError> {
        let unsupported_input = matches!(
            point.input_type.as_str(),
            "button"
                | "checkbox"
                | "color"
                | "file"
                | "hidden"
                | "image"
                | "radio"
                | "range"
                | "reset"
                | "submit"
        );
        if point.editable || point.tag == "textarea" || (point.tag == "input" && !unsupported_input)
        {
            Ok(())
        } else {
            Err(bad_request(
                "fill/type requires a text input, textarea, or contenteditable element",
            ))
        }
    }

    pub(super) async fn start_click_observation(&self, context: &str) -> Result<(), DaemonError> {
        self.eval_value_in(context, START_CLICK_OBSERVATION, false)
            .await?;
        Ok(())
    }

    pub(super) async fn click_completion(
        &mut self,
        context: &str,
        before: &HashSet<String>,
        activate_popup: bool,
        timeout: Duration,
    ) -> Result<Value, DaemonError> {
        let (navigated, download) = self.settle_link_navigation(context, timeout).await?;
        self.refresh_prompts(Duration::ZERO).await?;
        let dialog = self.active_prompt().map(|prompt| {
            json!({
                "open": true,
                "context": prompt.context,
                "type": prompt.kind,
                "message": prompt.message,
                "defaultValue": prompt.default_value,
            })
        });
        let mut popup = None;
        if dialog.is_none() {
            if let Some(new_context) = self
                .contexts()
                .await?
                .iter()
                .filter_map(|value| value.get("context").and_then(Value::as_str))
                .find(|candidate| !before.contains(*candidate))
                .map(str::to_string)
            {
                let url = self
                    .eval_value_in(&new_context, "location.href", false)
                    .await
                    .unwrap_or(Value::Null);
                let title = self
                    .eval_value_in(&new_context, "document.title", false)
                    .await
                    .unwrap_or(Value::Null);
                popup = Some(json!({
                    "id": new_context,
                    "active": activate_popup,
                    "url": url,
                    "title": title,
                }));
                if activate_popup {
                    let id = popup
                        .as_ref()
                        .and_then(|value| value.get("id"))
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    self.call("browsingContext.activate", json!({"context": &id}))
                        .await?;
                    self.active_context = id;
                    self.active_frame = None;
                    self.pages.entry(self.active_context.clone()).or_default();
                }
            }
        }
        let mut outcome = json!({"navigated": navigated});
        if !navigated && dialog.is_none() {
            let changes = self
                .eval_value_in(
                    context,
                    "globalThis[Symbol.for('agentfox.clickObservation')]?.finish() ?? []",
                    false,
                )
                .await
                .unwrap_or_else(|_| json!([]));
            if changes.as_array().is_some_and(|values| !values.is_empty()) {
                outcome["changes"] = changes;
            }
        }
        if navigated {
            outcome["url"] = self
                .eval_value_in(context, "location.href", false)
                .await
                .unwrap_or(Value::Null);
            outcome["title"] = self
                .eval_value_in(context, "document.title", false)
                .await
                .unwrap_or(Value::Null);
        }
        if let Some(dialog) = dialog {
            outcome["dialog"] = dialog;
        }
        if let Some(download) = download {
            outcome["download"] = download;
        }
        if let Some(popup) = popup {
            if activate_popup {
                outcome["tab"] = popup.clone();
            }
            outcome["popup"] = popup;
        }
        Ok(outcome)
    }

    pub(super) async fn focus_element(&mut self, selector: &str) -> Result<Value, DaemonError> {
        let point = self.element_point(selector, Reveal::EnabledTarget).await?;
        let scope = self.scope_context().to_string();
        self.pages.entry(scope).or_default().viewport = Some(point.viewport);
        let selector_json =
            serde_json::to_string(selector).map_err(|error| internal(error.to_string()))?;
        // Count focusables inside open shadow roots too, and report whether the
        // target precedes the focused element so traversal can go backwards,
        // as a person would, instead of wrapping through browser chrome.
        let focus_state = format!("(() => {{ const target=document.querySelector({selector_json}); if (!target) return {{eligible:false,focused:false,count:0,backward:false}}; const query='a[href],button,input,select,textarea,summary,[contenteditable=true],[tabindex]:not([tabindex=\"-1\"])'; const usable=e => !e.disabled && e.getClientRects().length && getComputedStyle(e).visibility!=='hidden'; const all=[...document.querySelectorAll(query)].filter(usable); let nested=0; const walk=root => {{ for (const host of root.querySelectorAll('*')) {{ if (host.shadowRoot) {{ nested+=[...host.shadowRoot.querySelectorAll(query)].filter(usable).length; walk(host.shadowRoot); }} }} }}; walk(document); const active=document.activeElement; const backward=!!active && active!==document.body && active!==target && !target.contains(active) && !!(active.compareDocumentPosition(target) & Node.DOCUMENT_POSITION_PRECEDING); return {{eligible:all.includes(target),focused:active===target||target.contains(active),count:all.length+nested,backward}}; }})()");
        let initial = self.eval_value(&focus_state, false).await?;
        if initial.get("eligible").and_then(Value::as_bool) != Some(true) {
            return Err(unsupported(
                "focus target is not in the bounded native keyboard tab order",
            ));
        }
        // Closed shadow roots are invisible to the page count; leave headroom.
        let limit = initial
            .get("count")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .saturating_add(8)
            .min(64);
        let key = if initial.get("backward").and_then(Value::as_bool) == Some(true) {
            key_chord("shift+tab")?
        } else {
            key_tap("\u{E004}")
        };
        let mut focused = initial.get("focused").and_then(Value::as_bool) == Some(true);
        let mut presses = 0;
        while !focused && presses < limit {
            let actions = self.key_timing(key.clone())?;
            self.keyboard_actions(actions).await?;
            presses += 1;
            focused = self
                .eval_value(&focus_state, false)
                .await?
                .get("focused")
                .and_then(Value::as_bool)
                == Some(true);
        }
        if !focused {
            return Err(bad_request(format!(
                "native keyboard traversal did not focus the target after {presses} Tab presses"
            )));
        }
        Ok(
            json!({"success":true,"message":format!("focused {selector} with {presses} trusted Tab presses")}),
        )
    }

    pub(super) async fn element_action_shared(
        &mut self,
        action: &str,
        shared_id: &str,
        label: &str,
        payload: &Value,
    ) -> Result<Value, DaemonError> {
        if action == "upload" {
            return self.upload_shared(shared_id, payload).await;
        }
        if action == "focus" {
            let mut presses = 0usize;
            loop {
                let focused = self
                    .node_call(
                        shared_id,
                        "e => {const r=e.getRootNode();return r.activeElement===e||e.contains(r.activeElement)}",
                        false,
                    )
                    .await?
                    .as_bool()
                    .unwrap_or(false);
                if focused {
                    return Ok(
                        json!({"success":true,"message":format!("focused {label} with {presses} trusted Tab presses"),"trustedInput":true}),
                    );
                }
                if presses >= 64 {
                    return Err(bad_request("native keyboard traversal did not focus the shadow target after 64 Tab presses"));
                }
                let actions = self.key_timing(key_tap("\u{E004}"))?;
                self.keyboard_actions(actions).await?;
                presses += 1;
            }
        }
        let point = self
            .element_point_shared(shared_id, Reveal::for_action(action))
            .await?;
        let scope = self.scope_context().to_string();
        self.pages.entry(scope).or_default().viewport = Some(point.viewport);
        if point.disabled && !matches!(action, "hover" | "scrollintoview") {
            return Err(bad_request("Element is disabled"));
        }
        match action {
            "click" | "dblclick" | "hover" => {
                let context = self.scope_context().to_string();
                let before: HashSet<String> = self
                    .contexts()
                    .await?
                    .iter()
                    .filter_map(|value| value.get("context").and_then(Value::as_str))
                    .map(str::to_string)
                    .collect();
                if action == "click" {
                    self.discard_link_navigation_events().await?;
                    self.start_click_observation(&context).await?;
                }
                let points = self.pointer_action((point.x, point.y), action).await?;
                let mut result = json!({"success":true,"message":format!("{action} {label}"),"humanizedPoints":points,"trustedInput":true,"navigated":false});
                if action == "click" {
                    let completion = self
                        .click_completion(
                            &context,
                            &before,
                            payload
                                .get("new_tab")
                                .and_then(Value::as_bool)
                                .unwrap_or(false),
                            Duration::from_millis(
                                payload
                                    .get("timeout_ms")
                                    .and_then(json_u64)
                                    .unwrap_or(10_000)
                                    .min(30_000),
                            ),
                        )
                        .await?;
                    result
                        .as_object_mut()
                        .unwrap()
                        .extend(completion.as_object().unwrap().clone());
                }
                Ok(result)
            }
            "fill" | "type" => {
                Self::ensure_text_target(&point)?;
                self.pointer_action((point.x, point.y), "click").await?;
                let text = required_str(payload, "text")?;
                self.type_text(
                    &text,
                    action == "fill",
                    payload.get("delay_ms").and_then(json_u64),
                )
                .await?;
                let value = self
                    .node_call(
                        shared_id,
                        "e => e.isContentEditable ? e.textContent : e.value",
                        false,
                    )
                    .await?;
                if action == "fill" && value.as_str() != Some(text.as_str()) {
                    return Err(bad_request("fill did not reach the requested value"));
                }
                Ok(
                    json!({"success":true,"message":format!("{action} {label}"),"trustedInput":true,"value":value}),
                )
            }
            "check" | "uncheck" => {
                if !matches!(point.input_type.as_str(), "checkbox" | "radio") {
                    return Err(bad_request(
                        "check/uncheck requires a checkbox or radio input",
                    ));
                }
                let desired = action == "check";
                if point.input_type == "radio" && !desired {
                    return Err(unsupported(
                        "native input cannot uncheck a radio with trusted pointer behavior",
                    ));
                }
                if point.checked != desired {
                    self.pointer_action((point.x, point.y), "click").await?;
                }
                let checked = self
                    .node_call(shared_id, "e => !!e.checked", false)
                    .await?
                    .as_bool();
                if checked != Some(desired) {
                    return Err(bad_request(format!(
                        "{action} did not reach the requested state"
                    )));
                }
                Ok(
                    json!({"success":true,"message":format!("{action} {label}"),"trustedInput":true,"checked":desired}),
                )
            }
            "select" => {
                if point.tag != "select" {
                    return Err(bad_request("select requires a select element"));
                }
                let values = payload
                    .get("values")
                    .and_then(Value::as_array)
                    .ok_or_else(|| bad_request("values must be a one-item string list"))?;
                if values.len() != 1 || !values[0].is_string() {
                    return Err(unsupported(
                        "native-bidi-v2 supports one selected value at a time",
                    ));
                }
                let wanted = values[0].as_str().unwrap_or_default();
                let wanted_json =
                    serde_json::to_string(wanted).map_err(|error| internal(error.to_string()))?;
                let index = self.node_call(shared_id, &format!("e => [...e.options].findIndex(o=>o.value==={wanted_json}||o.label==={wanted_json}||o.text==={wanted_json})"), false).await?.as_i64()
                    .ok_or_else(|| internal("select option index is not numeric"))?;
                if index < 0 {
                    return Err(not_found(format!(
                        "Select option {wanted:?} does not exist"
                    )));
                }
                self.pointer_action((point.x, point.y), "click").await?;
                let mut dropdown = false;
                if self.browser.as_deref().is_some_and(PersistentBidi::is_pipe) {
                    let opened = self
                        .node_call(
                            shared_id,
                            &format!("e => ({SELECT_DROPDOWN_OPEN})(e)"),
                            true,
                        )
                        .await?;
                    dropdown = self.await_select_dropdown(opened).await?;
                }
                let mut keys = vec![key_tap("\u{E011}")];
                for _ in 0..index {
                    keys.push(key_tap("\u{E015}"));
                }
                keys.push(key_tap("\u{E007}"));
                let actions = self.key_timing(keys.into_iter().flatten().collect())?;
                self.keyboard_actions(actions).await?;
                if dropdown {
                    self.node_call(
                        shared_id,
                        &format!("e => ({SELECT_DROPDOWN_COMMIT})(e, {wanted_json})"),
                        true,
                    )
                    .await?;
                }
                let selected = self.node_call(shared_id, "e => ({value:e.value,label:e.selectedOptions[0]?.label||e.selectedOptions[0]?.text||''})", false).await?;
                if selected.get("value").and_then(Value::as_str) != Some(wanted)
                    && selected.get("label").and_then(Value::as_str) != Some(wanted)
                {
                    return Err(bad_request(format!(
                        "native select did not end on {wanted:?}"
                    )));
                }
                Ok(
                    json!({"success":true,"message":format!("select {label}"),"trustedInput":true,"value":selected.get("value"),"label":selected.get("label")}),
                )
            }
            "scrollintoview" => Ok(
                json!({"success":true,"message":format!("scrollintoview {label}"),"trustedInput":true}),
            ),
            _ => Err(bad_request(format!("Unknown element action: {action}"))),
        }
    }

    pub(super) async fn element_action(
        &mut self,
        action: &str,
        payload: &Value,
    ) -> Result<Value, DaemonError> {
        let requested = required_str(payload, "selector")?;
        if let Some(reference) = self.element_ref(&requested) {
            if let Some(shared_id) = reference.shared_id {
                return self
                    .element_action_shared(action, &shared_id, &requested, payload)
                    .await;
            }
        }
        let selector = self.resolve_selector(&requested)?;
        if action == "upload" {
            return self.upload(&selector, payload).await;
        }
        if action == "focus" {
            return self.focus_element(&selector).await;
        }
        let point = self
            .element_point(&selector, Reveal::for_action(action))
            .await?;
        let scope = self.scope_context().to_string();
        self.pages.entry(scope).or_default().viewport = Some(point.viewport);
        if point.disabled && !matches!(action, "hover" | "scrollintoview") {
            return Err(bad_request("Element is disabled"));
        }
        match action {
            "click" | "dblclick" | "hover" => {
                let before: HashSet<String> = self
                    .contexts()
                    .await?
                    .iter()
                    .filter_map(|value| value.get("context").and_then(Value::as_str))
                    .map(str::to_string)
                    .collect();
                let context = self.scope_context().to_string();
                if action == "click" {
                    self.discard_link_navigation_events().await?;
                    self.start_click_observation(&context).await?;
                }
                let points = self.pointer_action((point.x, point.y), action).await?;
                let mut result = json!({"success":true,"message":format!("{action} {selector}"),"humanizedPoints":points,"navigated":false});
                if action == "click" {
                    let completion = self
                        .click_completion(
                            &context,
                            &before,
                            payload
                                .get("new_tab")
                                .and_then(Value::as_bool)
                                .unwrap_or(false),
                            Duration::from_millis(
                                payload
                                    .get("timeout_ms")
                                    .and_then(json_u64)
                                    .unwrap_or(10_000)
                                    .min(30_000),
                            ),
                        )
                        .await?;
                    result
                        .as_object_mut()
                        .unwrap()
                        .extend(completion.as_object().unwrap().clone());
                    if payload.get("new_tab").and_then(Value::as_bool) == Some(true)
                        && result.get("popup").is_none()
                    {
                        return Err(DaemonError::new(
                            504,
                            "timeout",
                            "click opened no new tab within 10 seconds",
                        ));
                    }
                }
                Ok(result)
            }
            "fill" | "type" => {
                Self::ensure_text_target(&point)?;
                self.pointer_action((point.x, point.y), "click").await?;
                let text = required_str(payload, "text")?;
                let delay = payload.get("delay_ms").and_then(json_u64);
                self.type_text(&text, action == "fill", delay).await?;
                let selector_json = serde_json::to_string(&selector)
                    .map_err(|error| internal(error.to_string()))?;
                let value = self.eval_value(&format!("(()=>{{const e=document.querySelector({selector_json});return e.isContentEditable?e.textContent:e.value}})()"), false).await?;
                if action == "fill" && value.as_str() != Some(text.as_str()) {
                    return Err(bad_request("fill did not reach the requested value"));
                }
                Ok(json!({"success":true,"message":format!("{action} {selector}"),"value":value}))
            }
            "check" | "uncheck" => {
                if !matches!(point.input_type.as_str(), "checkbox" | "radio") {
                    return Err(bad_request(
                        "check/uncheck requires a checkbox or radio input",
                    ));
                }
                let desired = action == "check";
                if point.input_type == "radio" && !desired {
                    return Err(unsupported(
                        "native input cannot uncheck a radio with trusted pointer behavior",
                    ));
                }
                if point.checked != desired {
                    self.pointer_action((point.x, point.y), "click").await?;
                }
                let selector_json = serde_json::to_string(&selector)
                    .map_err(|error| internal(error.to_string()))?;
                let checked = self
                    .eval_value(
                        &format!("!!document.querySelector({selector_json}).checked"),
                        false,
                    )
                    .await?;
                if checked.as_bool() != Some(desired) {
                    return Err(bad_request(format!(
                        "{action} did not reach the requested state"
                    )));
                }
                Ok(
                    json!({"success":true,"message":format!("{action} {selector}"),"checked":desired}),
                )
            }
            "select" => {
                if point.tag != "select" {
                    return Err(bad_request("select requires a select element"));
                }
                let values = payload
                    .get("values")
                    .and_then(Value::as_array)
                    .ok_or_else(|| bad_request("values must be a one-item string list"))?;
                if values.len() != 1 || !values[0].is_string() {
                    return Err(unsupported(
                        "native-bidi-v2 currently supports one selected value at a time",
                    ));
                }
                let wanted = values[0].as_str().unwrap_or_default();
                let selector_json = serde_json::to_string(&selector)
                    .map_err(|error| internal(error.to_string()))?;
                let wanted_json =
                    serde_json::to_string(wanted).map_err(|error| internal(error.to_string()))?;
                let index = self
                    .eval_value(
                        &format!("(() => {{ const e=document.querySelector({selector_json}); return [...e.options].findIndex(o => o.value==={wanted_json} || o.label==={wanted_json} || o.text==={wanted_json}); }})()"),
                        false,
                    )
                    .await?
                    .as_i64()
                    .ok_or_else(|| internal("select option index is not numeric"))?;
                if index < 0 {
                    return Err(not_found(format!(
                        "Select option {wanted:?} does not exist"
                    )));
                }
                self.pointer_action((point.x, point.y), "click").await?;
                let mut dropdown = false;
                if self.browser.as_deref().is_some_and(PersistentBidi::is_pipe) {
                    let opened = self
                        .eval_value(
                            &format!(
                                "({SELECT_DROPDOWN_OPEN})(document.querySelector({selector_json}))"
                            ),
                            true,
                        )
                        .await?;
                    dropdown = self.await_select_dropdown(opened).await?;
                }
                let mut keys = vec![key_tap("\u{E011}")];
                for _ in 0..index {
                    keys.push(key_tap("\u{E015}"));
                }
                keys.push(key_tap("\u{E007}"));
                let actions = self.key_timing(keys.into_iter().flatten().collect())?;
                self.keyboard_actions(actions).await?;
                if dropdown {
                    self.eval_value(
                        &format!("({SELECT_DROPDOWN_COMMIT})(document.querySelector({selector_json}), {wanted_json})"),
                        true,
                    )
                    .await?;
                }
                let selected = self
                    .eval_value(
                        &format!("(() => {{ const e=document.querySelector({selector_json}),o=e.selectedOptions[0]; return o?{{value:o.value,label:o.label||o.text}}:null; }})()"),
                        false,
                    )
                    .await?;
                if selected.get("value").and_then(Value::as_str) != Some(wanted)
                    && selected.get("label").and_then(Value::as_str) != Some(wanted)
                {
                    return Err(bad_request(format!(
                        "native select did not end on {wanted:?}"
                    )));
                }
                Ok(
                    json!({"success":true,"message":format!("select {selector}"),"value":selected.get("value"),"label":selected.get("label")}),
                )
            }
            "scrollintoview" => {
                Ok(json!({"success":true,"message":format!("scrollintoview {selector}")}))
            }
            _ => Err(bad_request(format!("Unknown element action: {action}"))),
        }
    }

    pub(super) async fn locate_node(&self, selector: &str) -> Result<String, DaemonError> {
        let located = self
            .call(
                "browsingContext.locateNodes",
                json!({
                    "context": self.scope_context(),
                    "locator": {"type":"css","value":selector},
                    "maxNodeCount": 1,
                }),
            )
            .await?;
        located
            .get("nodes")
            .and_then(Value::as_array)
            .and_then(|nodes| nodes.first())
            .and_then(|node| node.get("sharedId"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| not_found("Selector did not match an element"))
    }

    pub(super) async fn upload(
        &self,
        selector: &str,
        payload: &Value,
    ) -> Result<Value, DaemonError> {
        let shared_id = self.locate_node(selector).await?;
        self.upload_shared(&shared_id, payload).await
    }

    pub(super) async fn upload_shared(
        &self,
        shared_id: &str,
        payload: &Value,
    ) -> Result<Value, DaemonError> {
        let files = payload
            .get("files")
            .and_then(Value::as_array)
            .ok_or_else(|| bad_request("files must be a list of paths"))?;
        if files.is_empty() || files.len() > 16 || !files.iter().all(Value::is_string) {
            return Err(bad_request("files must contain between 1 and 16 paths"));
        }
        let mut paths = Vec::with_capacity(files.len());
        for path in files.iter().filter_map(Value::as_str) {
            let path = fs::canonicalize(path)
                .map_err(|error| bad_request(format!("cannot read {path}: {error}")))?;
            if !path.is_file() {
                return Err(bad_request(format!(
                    "{} is not a regular file",
                    path.display()
                )));
            }
            paths.push(path.to_string_lossy().into_owned());
        }
        self.call(
            "input.setFiles",
            json!({
                "context": self.scope_context(),
                "element": {"sharedId": shared_id},
                "files": paths,
            }),
        )
        .await?;
        Ok(json!({"success":true,"message":"upload","trustedInput":true}))
    }

    pub(super) async fn keyboard_command(
        &mut self,
        command: &str,
        payload: &Value,
    ) -> Result<Value, DaemonError> {
        if let Some(selector) = payload.get("selector").and_then(Value::as_str) {
            let point = match self.element_ref(selector).and_then(|value| value.shared_id) {
                Some(shared_id) => {
                    self.element_point_shared(&shared_id, Reveal::EnabledTarget)
                        .await?
                }
                None => {
                    let selector = self.resolve_selector(selector)?;
                    self.element_point(&selector, Reveal::EnabledTarget).await?
                }
            };
            self.pointer_action((point.x, point.y), "click").await?;
        }
        match command {
            "press" | "key" => {
                let key = required_str(payload, "key")?;
                let actions = self.key_timing(key_chord(&key)?)?;
                self.keyboard_actions(actions).await?;
            }
            "keydown" | "keyup" => {
                let key = webdriver_key(&required_str(payload, "key")?);
                self.perform_actions(
                    json!([{"type":"key","id":"agentfox-keyboard","actions":[{
                        "type": if command == "keydown" {"keyDown"} else {"keyUp"},
                        "value": key,
                    }]}]),
                    false,
                )
                .await?;
            }
            "keyboard" => {
                let action = required_str(payload, "action")?;
                let text = required_str(payload, "text")?;
                match action.as_str() {
                    "type" | "inserttext" => self.type_text(&text, false, None).await?,
                    "keydown" | "keyup" => {
                        let key = webdriver_key(&text);
                        self.perform_actions(
                            json!([{"type":"key","id":"agentfox-keyboard","actions":[{
                                "type": if action == "keydown" {"keyDown"} else {"keyUp"},
                                "value": key,
                            }]}]),
                            false,
                        )
                        .await?;
                    }
                    _ => return Err(bad_request(format!("Unknown keyboard action: {action}"))),
                }
            }
            _ => return Err(bad_request(format!("Unknown keyboard command: {command}"))),
        }
        Ok(json!({"success":true}))
    }

    pub(super) async fn drag(&mut self, payload: &Value) -> Result<Value, DaemonError> {
        let source = required_str(payload, "source")?;
        let target = required_str(payload, "target")?;
        let source_reference = self.element_ref(&source);
        let point = match source_reference
            .as_ref()
            .and_then(|value| value.shared_id.as_deref())
        {
            Some(shared_id) => {
                self.element_point_shared(shared_id, Reveal::EnabledTarget)
                    .await?
            }
            None => {
                let selector = self.resolve_selector(&source)?;
                self.element_point(&selector, Reveal::EnabledTarget).await?
            }
        };
        let scope = self.scope_context().to_string();
        self.pages.entry(scope).or_default().viewport = Some(point.viewport);
        let source_node = match source_reference.and_then(|value| value.shared_id) {
            Some(shared_id) => shared_id,
            None => self.target_shared_id(&source).await?,
        };
        let target_node = self.target_shared_id(&target).await?;
        self.release_actions().await;
        let (source_duration, target_duration, hold, settle) = match humanize_limit()? {
            Some(limit) => {
                let maximum = u64::try_from(limit.as_millis()).unwrap_or(u64::MAX);
                (
                    self.entropy.range(50, 100).min(maximum),
                    self.entropy.range(320, 620).min(maximum),
                    self.entropy.range(70, 140).min(maximum),
                    self.entropy.range(100, 200).min(maximum),
                )
            }
            None => (0, 0, 0, 0),
        };
        let origin = self.pointer_origin().await?;
        let mut actions = self.pointer_moves((point.x, point.y), origin)?;
        let points = actions
            .iter()
            .filter(|action| action["type"] == "pointerMove")
            .count();
        self.pack_pointer_samples(&mut actions, points);
        actions.push(json!({"type":"pointerMove","x":0,"y":0,"duration":source_duration,"origin":{"type":"element","element":{"sharedId":source_node}}}));
        actions.push(json!({"type":"pointerDown","button":0}));
        if hold > 0 {
            actions.push(json!({"type":"pause","duration":hold}));
        }
        actions.push(json!({"type":"pointerMove","x":0,"y":0,"duration":target_duration,"origin":{"type":"element","element":{"sharedId":target_node}}}));
        if settle > 0 {
            actions.push(json!({"type":"pause","duration":settle}));
        }
        actions.push(json!({"type":"pointerUp","button":0}));
        self.perform_actions(
            json!([{"type":"pointer","id":"agentfox-mouse","parameters":{"pointerType":"mouse"},"actions":actions}]),
            true,
        )
        .await?;
        if let Ok(value) = self
            .node_call(
                &target_node,
                &format!("e => ({ELEMENT_POINT})(e, false)"),
                true,
            )
            .await
        {
            if let Ok(point) = parse_element_point(&value) {
                self.remember_cursor((point.x, point.y), origin);
            }
        }
        Ok(json!({"success":true,"message":"native drag gesture completed","trustedInput":true}))
    }

    async fn scroll_offsets(
        &self,
        target: Option<&str>,
        settle: bool,
    ) -> Result<Value, DaemonError> {
        let function = format!("e => ({SCROLL_OFFSETS})(e, {settle})");
        match target {
            Some(target) => self.node_call(target, &function, true).await,
            None => self.eval_value(&format!("({function})(null)"), true).await,
        }
    }

    pub(super) async fn scroll(&mut self, payload: &Value) -> Result<Value, DaemonError> {
        let amount = payload.get("amount").and_then(json_u64).unwrap_or(500);
        let device = payload["device"].as_str().unwrap_or("mouse");
        let notches = payload.get("notches").and_then(json_u64);
        if notches.is_some() && device != "mouse" {
            return Err(bad_request("notches requires device=mouse"));
        }
        let (dx, dy, axis) = match payload["direction"].as_str().unwrap_or("down") {
            "up" => (0, -1_i64, "y"),
            "down" => (0, 1, "y"),
            "left" => (-1, 0, "x"),
            "right" => (1, 0, "x"),
            _ => return Err(bad_request("direction must be up, down, left, or right")),
        };
        let (x, y, target) = match payload["selector"].as_str() {
            Some(selector) => {
                let id = self.target_shared_id(selector).await?;
                let point = self
                    .element_point_shared(&id, Reveal::EnabledTarget)
                    .await?;
                (point.x, point.y, Some(id))
            }
            None => {
                // Real wheels scroll under the cursor: keep the last pointer
                // position, or start from the viewport centre.
                let viewport = self.eval_value("[innerWidth,innerHeight]", false).await?;
                let (width, height) = viewport[0]
                    .as_i64()
                    .zip(viewport[1].as_i64())
                    .ok_or_else(|| internal("viewport size unavailable"))?;
                let origin = self.pointer_origin().await?;
                let cursor = self
                    .pages
                    .get(&self.active_context)
                    .and_then(|page| page.cursor)
                    .map(|(x, y)| (x.saturating_sub(origin.0), y.saturating_sub(origin.1)))
                    .filter(|&(x, y)| x >= 0 && y >= 0 && x < width && y < height);
                let (x, y) = cursor.unwrap_or((width / 2, height / 2));
                (x, y, None)
            }
        };
        // The wheel event must not appear somewhere the pointer never moved.
        let origin = self.pointer_origin().await?;
        let at_cursor = self
            .pages
            .get(&self.active_context)
            .and_then(|page| page.cursor)
            == Some((x.saturating_add(origin.0), y.saturating_add(origin.1)));
        if !at_cursor {
            let scope = self.scope_context().to_string();
            let viewport = self.eval_value("[innerWidth,innerHeight]", false).await?;
            self.pages.entry(scope).or_default().viewport =
                viewport[0].as_i64().zip(viewport[1].as_i64());
            self.pointer_action((x, y), "move").await?;
        }
        let limit = humanize_limit()?;
        let before = self.scroll_offsets(target.as_deref(), false).await?;
        let mut after = before.clone();
        let mut sent = 0;
        let pipe = self.browser.as_deref().is_some_and(PersistentBidi::is_pipe);
        if !pipe {
            if notches.is_some() || device != "mouse" {
                return Err(bad_request(
                    "native wheel devices and notches require pipe transport",
                ));
            }
            let amount = amount as i64; // Canonical contract limits amount to a safe JS integer.
            self.wheel_at((x, y), (dx * amount, dy * amount), limit)
                .await?;
            after = self.scroll_offsets(target.as_deref(), true).await?;
        } else if device == "touchpad" && amount > 0 {
            // Keep the gesture bounded to sensible native input magnitudes.
            let pixels = amount.min(100_000) as i64;
            let duration = limit.map_or(32, |budget| {
                (pixels.unsigned_abs() / 4)
                    .clamp(32, 240)
                    .min(budget.as_millis() as u64)
            });
            self.perform_actions(
                json!([{"type":"wheel","id":"agentfox-wheel","actions":[{
                    "type":"scroll","origin":"viewport","x":x,"y":y,"deltaX":dx * pixels,
                    "deltaY":dy * pixels,"duration":duration,"agentfox:device":"touchpad"
                }]}]),
                false,
            )
            .await?;
            after = self.scroll_offsets(target.as_deref(), true).await?;
        } else if device == "mouse" {
            let mut count = notches
                .unwrap_or(u64::from(amount != 0))
                .min(MAX_SCROLL_NOTCHES);
            for _ in 0..3 {
                if count == 0 {
                    break;
                }
                let actions = self.entropy.wheel_notches((x, y), (dx, dy), count, limit);
                let previous = after;
                self.perform_actions(
                    json!([{"type":"wheel","id":"agentfox-wheel","actions":actions}]),
                    false,
                )
                .await?;
                sent += count;
                after = self.scroll_offsets(target.as_deref(), true).await?;
                if notches.is_some() {
                    break;
                }
                let sign = (dx + dy) as f64;
                let observed = scroll_offset_delta(&previous, &after, axis) * sign;
                let traveled = scroll_offset_delta(&before, &after, axis) * sign;
                count = next_notch_batch(amount as f64 - traveled, observed, count)
                    .min(MAX_SCROLL_NOTCHES - sent);
            }
        }
        Ok(json!({
            "success":true, "device":if pipe {device} else {"bidi"}, "notches":sent,
            "scroll":after["viewport"], "targetScroll":after["target"],
            "delta":{"x":scroll_offset_delta(&before,&after,"x"),"y":scroll_offset_delta(&before,&after,"y")}
        }))
    }

    pub(super) async fn wheel_at(
        &mut self,
        position: (i64, i64),
        delta: (i64, i64),
        limit: Option<Duration>,
    ) -> Result<(), DaemonError> {
        let ticks = self.entropy.wheel_ticks(position, delta, limit);
        self.perform_actions(
            json!([{"type":"wheel","id":"agentfox-wheel","actions":ticks}]),
            false,
        )
        .await
    }

    pub(super) async fn mouse(&mut self, payload: &Value) -> Result<Value, DaemonError> {
        let action = required_str(payload, "action")?;
        match action.as_str() {
            "move" => {
                let x = payload
                    .get("x")
                    .and_then(json_i64)
                    .ok_or_else(|| bad_request("x is required"))?;
                let y = payload
                    .get("y")
                    .and_then(json_i64)
                    .ok_or_else(|| bad_request("y is required"))?;
                let viewport = self.eval_value("[innerWidth,innerHeight]", false).await?;
                let viewport = viewport[0].as_i64().zip(viewport[1].as_i64());
                let scope = self.scope_context().to_string();
                self.pages.entry(scope).or_default().viewport = viewport;
                self.pointer_action((x, y), "move").await?;
            }
            "down" | "up" => {
                let button = mouse_button(
                    payload
                        .get("button")
                        .and_then(Value::as_str)
                        .unwrap_or("left"),
                )?;
                self.perform_actions(
                    json!([{"type":"pointer","id":"agentfox-mouse","parameters":{"pointerType":"mouse"},"actions":[{
                        "type":if action == "down" {"pointerDown"} else {"pointerUp"},"button":button
                    }]}]),
                    false,
                )
                .await?;
            }
            "wheel" => {
                let dx = payload
                    .get("dx")
                    .and_then(|value| {
                        value
                            .as_i64()
                            .or_else(|| value.as_f64().map(|value| value.round() as i64))
                    })
                    .unwrap_or(0);
                let dy = payload
                    .get("dy")
                    .and_then(|value| {
                        value
                            .as_i64()
                            .or_else(|| value.as_f64().map(|value| value.round() as i64))
                    })
                    .unwrap_or(0);
                self.wheel_at((0, 0), (dx, dy), humanize_limit()?).await?;
            }
            _ => return Err(bad_request(format!("Unknown mouse action: {action}"))),
        }
        Ok(json!({"success":true}))
    }

    pub(super) async fn wait(&self, payload: &Value) -> Result<Value, DaemonError> {
        if let Some(milliseconds) = payload.get("ms").and_then(json_i64) {
            tokio::time::sleep(Duration::from_millis(milliseconds.clamp(0, 30_000) as u64)).await;
            return Ok(json!({"success":true}));
        }
        let timeout = Duration::from_millis(
            payload
                .get("timeout_ms")
                .and_then(json_u64)
                .unwrap_or(30_000)
                .min(30_000),
        );
        let deadline = Instant::now() + timeout;
        loop {
            let ready = if let Some(url) = payload.get("url").and_then(Value::as_str) {
                self.eval_value("location.href", false)
                    .await?
                    .as_str()
                    .is_some_and(|current| glob_match(url, current))
            } else if let Some(load) = payload.get("load").and_then(Value::as_str) {
                let state = self.eval_value("document.readyState", false).await?;
                match load {
                    "domcontentloaded" => {
                        matches!(state.as_str(), Some("interactive" | "complete"))
                    }
                    "load" | "networkidle" => state.as_str() == Some("complete"),
                    _ => {
                        return Err(bad_request(
                            "load must be domcontentloaded, load, or networkidle",
                        ))
                    }
                }
            } else if let Some(function) = payload.get("fn").and_then(Value::as_str) {
                let function = function.trim();
                let expression = if function.starts_with("function")
                    || function.starts_with('(')
                    || function.starts_with("async")
                {
                    format!("Boolean(({function})())")
                } else {
                    format!("Boolean({function})")
                };
                self.eval_page_value(&expression, true).await?.as_bool() == Some(true)
            } else if let Some(text) = payload.get("text").and_then(Value::as_str) {
                let text =
                    serde_json::to_string(text).map_err(|error| internal(error.to_string()))?;
                self.eval_value(
                    &format!("(document.body?.innerText||'').includes({text})"),
                    false,
                )
                .await?
                .as_bool()
                    == Some(true)
            } else if let Some(selector) = payload.get("selector").and_then(Value::as_str) {
                let selector = self.resolve_selector(selector)?;
                let selector = serde_json::to_string(&selector)
                    .map_err(|error| internal(error.to_string()))?;
                let state = payload
                    .get("state")
                    .and_then(Value::as_str)
                    .unwrap_or("visible");
                let expression = match state {
                    "attached" => format!("!!document.querySelector({selector})"),
                    "detached" => format!("!document.querySelector({selector})"),
                    "visible" => format!("(() => {{const e=document.querySelector({selector});if(!e)return false;const r=e.getBoundingClientRect(),s=getComputedStyle(e);return r.width>0&&r.height>0&&s.display!=='none'&&s.visibility!=='hidden';}})()"),
                    "hidden" => format!("(() => {{const e=document.querySelector({selector});if(!e)return true;const r=e.getBoundingClientRect(),s=getComputedStyle(e);return r.width===0||r.height===0||s.display==='none'||s.visibility==='hidden';}})()"),
                    _ => return Err(bad_request("state must be attached, detached, visible, or hidden")),
                };
                self.eval_value(&expression, false).await?.as_bool() == Some(true)
            } else {
                return Err(bad_request(
                    "wait needs milliseconds, URL, load, function, text, or selector",
                ));
            };
            if ready {
                return Ok(json!({"success":true}));
            }
            if Instant::now() >= deadline {
                return Err(DaemonError::new(504, "timeout", "wait timed out"));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    pub(super) async fn find(&mut self, payload: &Value) -> Result<Value, DaemonError> {
        let kind = required_str(payload, "kind")?;
        if !matches!(
            kind.as_str(),
            "role"
                | "text"
                | "label"
                | "testid"
                | "button"
                | "link"
                | "textbox"
                | "checkbox"
                | "radio"
                | "combobox"
        ) {
            return Err(unsupported(
                "find supports role, text, label, testid, and common control roles",
            ));
        }
        let query = required_str(payload, "query")?;
        let all_frames = payload
            .get("all_frames")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let deep = payload
            .get("deep")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let snapshot = self
            .snapshot(
                &json!({"interactive": kind != "text", "all_frames": all_frames, "deep": deep}),
            )
            .await?;
        let mut elements = snapshot
            .get("elements")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for frame in snapshot
            .get("frames")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let context = frame.get("context").cloned().unwrap_or(Value::Null);
            for mut element in frame
                .get("elements")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
            {
                element["context"] = context.clone();
                elements.push(element);
            }
        }
        elements.extend(
            snapshot
                .get("shadowElements")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
        );
        let (wanted_role, wanted_name) = if kind == "role" {
            (
                Some(query.as_str()),
                payload.get("name").and_then(Value::as_str),
            )
        } else if kind == "text" {
            (None, Some(query.as_str()))
        } else if matches!(kind.as_str(), "label" | "testid") {
            (None, None)
        } else {
            (Some(kind.as_str()), Some(query.as_str()))
        };
        let exact = payload
            .get("exact")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let text_matches = |actual: &str, wanted: &str| {
            if exact || kind == "testid" {
                actual == wanted
            } else {
                actual.to_lowercase().contains(&wanted.to_lowercase())
            }
        };
        let mut matches = elements
            .into_iter()
            .filter(|element| {
                let role_match = wanted_role
                    .is_none_or(|role| element.get("role").and_then(Value::as_str) == Some(role));
                let name = element
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let name_match = wanted_name.is_none_or(|wanted| text_matches(name, wanted));
                let strategy_match = match kind.as_str() {
                    "label" => element
                        .get("label")
                        .and_then(Value::as_str)
                        .is_some_and(|label| text_matches(label, &query)),
                    "testid" => element
                        .get("testId")
                        .and_then(Value::as_str)
                        .is_some_and(|test_id| text_matches(test_id, &query)),
                    _ => true,
                };
                role_match && name_match && strategy_match
            })
            .collect::<Vec<_>>();
        if matches.is_empty() {
            return Err(DaemonError::new(
                404,
                "target_not_found",
                format!("find {query:?} matched no element; take a new interactive snapshot"),
            ));
        }
        if matches.len() > 1 {
            let candidates = matches
                .iter()
                .take(8)
                .map(|element| {
                    json!({
                        "ref": element.get("ref"),
                        "role": element.get("role"),
                        "name": element.get("name"),
                        "context": element.get("context"),
                    })
                })
                .collect::<Vec<_>>();
            return Err(DaemonError::new(
                409,
                "target_ambiguous",
                format!(
                    "find {query:?} matched {} elements; choose a returned ref",
                    matches.len()
                ),
            )
            .with_details(json!({"candidates":candidates,"truncated":matches.len()>8})));
        }
        let element = matches.pop().expect("one semantic match");
        let selector = element
            .get("ref")
            .and_then(Value::as_str)
            .ok_or_else(|| internal("find result has no ref"))?
            .to_string();
        let context = element
            .get("context")
            .and_then(Value::as_str)
            .map(str::to_string);
        let matched_context = context
            .clone()
            .unwrap_or_else(|| self.scope_context().to_string());
        let previous_frame = self.active_frame.clone();
        if let Some(context) = context.as_deref() {
            if self.context_top.get(context) != Some(&self.active_context) {
                return Err(not_found(
                    "find result frame is no longer in the active tab",
                ));
            }
            self.active_frame = (context != self.active_context).then(|| context.to_string());
        }
        let action = required_str(payload, "action")?;
        let result = match action.as_str() {
            "text" => self.get(&json!({"kind":"text","selector":selector})).await,
            "click" | "hover" | "focus" | "check" | "uncheck" => {
                self.element_action(&action, &json!({"selector":selector}))
                    .await
            }
            "fill" | "type" => match required_str(payload, "value") {
                Ok(value) => {
                    self.element_action(&action, &json!({"selector":selector,"text":value}))
                        .await
                }
                Err(error) => Err(error),
            },
            "select" => {
                self.element_action(
                    &action,
                    &json!({"selector":selector,"values":payload.get("values")}),
                )
                .await
            }
            _ => Err(unsupported(format!(
                "find action {action:?} is not supported by native-bidi-v2"
            ))),
        };
        self.active_frame = previous_frame;
        let mut result = result?;
        result["matchedContext"] = json!(matched_context);
        Ok(result)
    }
}

impl Entropy {
    pub(super) fn type_actions(
        &mut self,
        text: &str,
        clear: bool,
        explicit_delay: Option<u64>,
        limit: Option<Duration>,
    ) -> Result<Vec<Value>, DaemonError> {
        if text.chars().count() > 10_000 {
            return Err(bad_request(
                "text input is limited to 10,000 Unicode scalars",
            ));
        }
        let mut actions = Vec::new();
        if clear {
            actions.extend([
                json!({"type":"keyDown","value":"\u{E009}"}),
                json!({"type":"keyDown","value":"a"}),
                json!({"type":"keyUp","value":"a"}),
                json!({"type":"keyUp","value":"\u{E009}"}),
                json!({"type":"keyDown","value":"\u{E003}"}),
                json!({"type":"keyUp","value":"\u{E003}"}),
            ]);
        }
        let characters: Vec<String> = text.chars().map(|value| value.to_string()).collect();
        let max_delay = limit
            .map(|duration| {
                let total = u64::try_from(duration.as_millis()).unwrap_or(u64::MAX);
                total / u64::try_from(characters.len().max(1)).unwrap_or(1)
            })
            .unwrap_or(0);
        for character in characters {
            let (hold, gap) = match explicit_delay {
                Some(delay) => (0, delay),
                None if max_delay > 0 => {
                    let dwell = self.skewed_delay(20, 54) * max_delay.min(120) / 120;
                    let gap = self.skewed_delay(19, 92) * (max_delay - dwell).min(120) / 120;
                    (dwell, gap)
                }
                None => (0, 0),
            };
            actions.push(json!({"type":"keyDown","value":character}));
            if hold > 0 {
                actions.push(json!({"type":"pause","duration":hold}));
            }
            actions.push(json!({"type":"keyUp","value":character}));
            if gap > 0 {
                actions.push(json!({"type":"pause","duration":gap}));
            }
        }
        Ok(actions)
    }
}
