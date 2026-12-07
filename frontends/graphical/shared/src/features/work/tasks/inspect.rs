use super::*;
use crate::primitives::controls::Textarea;
use kanto_client::tasks::TaskControlConnection;
use kanto_contracts::tasks::{controls::SteerTask, TaskExecutionStatus};
use std::collections::BTreeMap;
#[derive(Clone, Default)]
struct Draft {
    text: String,
    operation: Option<SteerTask>,
    notice: Option<String>,
}
type Key = (String, String, i64);
fn key(app: Signal<AppState>, task: i64) -> Option<Key> {
    app.peek()
        .auth
        .owner_identity()
        .map(|b| (b.runtime_id.clone(), b.principal_id.clone(), task))
}

#[component]
pub(super) fn Inspect(
    app: Signal<AppState>,
    selected: Signal<Option<i64>>,
    refresh: Signal<u64>,
    on_load_chat: EventHandler<usize>,
    open: Signal<bool>,
) -> Element {
    let mut drafts = use_signal(BTreeMap::<Key, Draft>::new);
    let mut busy = use_signal(|| false);
    let mut after = use_signal(|| 0i64);
    use_effect(move || {
        let _ = selected();
        after.set(0);
    });
    let identity = use_memo(move || {
        let s = app.read();
        (
            selected(),
            s.auth.selection_epoch.clone(),
            s.runtime.selection_epoch.clone(),
            s.auth.owner_identity(),
            after(),
        )
    });
    let data = use_resource(move || {
        let identity = identity();
        let shown = open();
        let _ = refresh();
        let source = crate::features::run_view::capture(app);
        async move {
            let result = async {
                let Some(task) = identity.0.filter(|_| shown) else {
                    return Ok(None);
                };
                let endpoint = source.connection.endpoint.as_ref().map_err(Clone::clone)?;
                let view = endpoint.task(task).await?;
                let steering = endpoint.task_steering(task, identity.4).await?;
                let result = endpoint.task_result(task).await?;
                if !source.runtime_current() {
                    return Err(ClientError::StaleContext);
                }
                Ok(Some((view, steering, result)))
            }
            .await;
            (identity, result)
        }
    });
    let result = data().filter(|(id, _)| id == &identity()).map(|(_, r)| r);
    rsx! {
        if let Some(Err(error))=result.clone(){p {role:"alert",class:"text-xs text-kanto-danger","Task details unavailable: {error}"}}
        if let Some(Ok(Some((task,receipts,result))))=result {
            if let Some(key)=key(app,task.handle.task_id) {
                {
                    let draft=drafts.peek().get(&key).cloned().unwrap_or_default();
                    let id=task.handle.task_id;let chat=task.handle.chat_id as usize;
                    let field_key=key.clone();let send_key=key.clone();let clear_key=key.clone();let stop_key=key.clone();let navigate_key=key.clone();
                    let active = matches!(task.execution_status, TaskExecutionStatus::Queued | TaskExecutionStatus::Running);
                    let can_steer = active && task.can_steer;
                    let stop_source = crate::features::run_view::capture(app);
                    let steer_source = stop_source.clone();
                    rsx! {
                        article {class:"mt-3 border-t border-kanto-border pt-3 text-xs",aria_label:"Task details",
                            h3 {class:"font-semibold","Task #{id} · attempt {task.execution_status:?}"}
                            p {class:"whitespace-pre-wrap break-words","{task.objective}"}
                            p {class:"text-kanto-muted","Finished doesn't mean these criteria were met."}
                            ul {class:"list-disc pl-5",for criterion in task.acceptance_criteria {li {"{criterion}"}}}
                            p {"Model attempts {task.model_attempts_used}/{task.limits.model_attempts} · tools {task.tool_calls_used}/{task.limits.tool_calls} · worker limit {task.limits.parallel_workers}"}
                            if let Some(reason)=task.limit_reason {p {role:"status","Stopped at limit: {reason}"}}
                            if let Some(error)=task.error {p {class:"text-kanto-danger","{error}"}}
                            Div {class:"flex flex-wrap gap-2",
                                Button {class:"min-h-9 px-2 underline",onclick:move |_|{
                                    if self::key(app,id)!=Some(navigate_key.clone()){return;}
                                    if super::super::workers::navigation_blocked(&app.peek()){drafts.with_mut(|d|d.entry(navigate_key.clone()).or_default().notice=Some("Send or clear your draft before opening task history.".into()));return;}
                                    on_load_chat.call(chat);
                                },"Open task conversation"}
                                if active {Button {class:"min-h-9 px-2 text-kanto-danger",disabled:busy(),onclick:move |_|{
                                    if *busy.peek() || !*open.peek() || *selected.peek() != Some(id) || !stop_source.runtime_current() { return; }
                                    let source = stop_source.clone();
                                    let key = stop_key.clone();
                                    busy.set(true);
                                    spawn(async move {
                                        if !*open.peek() || *selected.peek() != Some(id) || !source.runtime_current() {
                                            busy.set(false);
                                            return;
                                        }
                                        let result = match &source.connection.endpoint {
                                            Ok(endpoint) => endpoint.cancel_task(id).await.map(|_| ()),
                                            Err(error) => Err(error.clone()),
                                        };
                                        busy.set(false);
                                        if source.runtime_current() {
                                            drafts.with_mut(|d|d.entry(key).or_default().notice = Some(match result {
                                                Ok(()) => "Stop requested. Check the task status.".into(),
                                                Err(e) => format!("Stop not confirmed: {e}"),
                                            }));
                                            refresh += 1;
                                        }
                                    });
                                },"Stop task subtree"}}
                            }
                            if let Some(result)=result {
                                p {"Result: run {result.handle.run_id}, up to message {result.through_message_id}"}

                            }
                            if let Some(notice)=draft.notice {p {role:"status",class:"text-kanto-secondary","{notice}"}}
                            if can_steer {
                                Textarea {class:"kanto-field mt-2 min-h-16 w-full",aria_label:"Task steering message",placeholder:"Message the task (applied on its next turn)",value:"{draft.text}",disabled:busy() || draft.operation.is_some(),oninput:move |e:FormEvent|drafts.with_mut(|d|d.entry(field_key.clone()).or_default().text=e.value())}
                                Button {class:"min-h-9 px-2 underline",disabled:busy() || draft.text.trim().is_empty(),onclick:move |_| {
                                    if *open.peek() && *selected.peek() == Some(id) {
                                        send(steer_source.clone(), send_key.clone(), drafts, busy, refresh);
                                    }
                                },if draft.operation.is_some(){"Check earlier steering"}else{"Send steering"}}
                            }
                            if !draft.text.is_empty(){Button {class:"min-h-9 px-2",disabled:busy(),onclick:move |_|{drafts.with_mut(|d|{d.remove(&clear_key);});},"Discard draft"}}
                            details {summary {class:"cursor-pointer py-2","Steering messages"}
                                for receipt in receipts.iter() {
                                    p {class:"whitespace-pre-wrap break-words","#{receipt.sequence} · " if receipt.applied_message_id.is_some(){"Applied to context"}else if active{"Received; not yet applied"}else{"Not applied before this attempt ended"} " · {receipt.message}"}
                                }
                                if receipts.len()==64 {
                                    {let cursor=receipts.last().map(|r|r.sequence).unwrap_or(0);rsx!{Button {class:"min-h-9 px-2 underline",onclick:move |_|after.set(cursor),"Later messages"}}}
                                }
                                if after()>0{Button {class:"min-h-9 px-2 underline",onclick:move |_|after.set(0),"First messages"}}
                            }
                        }
                    }
                }
            }
        }
    }
}
fn send(
    source: crate::features::run_view::Source,
    key: Key,
    mut drafts: Signal<BTreeMap<Key, Draft>>,
    mut busy: Signal<bool>,
    mut refresh: Signal<u64>,
) {
    let value = drafts.peek().get(&key).cloned().unwrap_or_default();
    if *busy.peek() || value.text.trim().is_empty() || !source.runtime_current() {
        return;
    }
    let retry = value.operation.is_some();
    if !retry && value.text.len() > 8192 {
        drafts.with_mut(|d| {
            d.entry(key).or_default().notice =
                Some("The message must be no more than 8192 bytes.".into());
        });
        return;
    }
    busy.set(true);
    spawn(async move {
        let result = async {
            let endpoint = source.connection.endpoint.as_ref().map_err(Clone::clone)?;
            let input = if let Some(input) = value.operation {
                input
            } else {
                SteerTask {
                    task_id: key.2,
                    operation_id: endpoint.task_operation_id().await?,
                    message: value.text,
                }
            };
            if !source.runtime_current() {
                return Err(ClientError::StaleContext);
            }
            drafts.with_mut(|d| d.entry(key.clone()).or_default().operation = Some(input.clone()));
            endpoint.steer_task(input).await
        }
        .await;
        busy.set(false);
        drafts.with_mut(|d| {
            let draft = d.entry(key).or_default();
            match result {
                Ok(receipt) => {
                    draft.text.clear();
                    draft.operation = None;
                    draft.notice = Some(format!("Message #{} received.", receipt.sequence));
                }
                Err(e) if !retry && (draft.operation.is_none() || e.definitely_rejected()) => {
                    draft.operation = None;
                    draft.notice = Some(format!("Couldn't send the message: {e}"));
                }
                Err(e) => {
                    draft.notice = Some(format!(
                        "Couldn't confirm the message: {e} Check before sending another."
                    ));
                }
            }
        });
        if source.runtime_current() {
            refresh += 1;
        }
    });
}
#[cfg(all(test, target_os = "linux", not(target_arch = "wasm32")))]
mod tests;
