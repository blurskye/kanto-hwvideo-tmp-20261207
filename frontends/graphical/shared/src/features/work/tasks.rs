//! Task views never own execution. Drafts remain mounted when this panel closes.
use crate::{
    models::AppState,
    primitives::controls::{Button, Div},
};
use dioxus::prelude::*;
use kanto_client::{connection::ClientError, tasks::TaskConnection};
mod create;
mod inspect;

#[component]
pub(crate) fn Tasks(app: Signal<AppState>, on_load_chat: EventHandler<usize>) -> Element {
    let mut open = use_signal(|| false);
    let mut selected = use_signal(|| None::<i64>);
    let mut refresh = use_signal(|| 0u64);
    let mut before = use_signal(|| None::<i64>);
    let view = use_memo(move || {
        let s = app.read();
        (
            s.auth.selection_epoch.clone(),
            s.runtime.selection_epoch.clone(),
            s.auth.binding.clone(),
        )
    });
    let page = use_resource(move || {
        let identity = view();
        let shown = open();
        let cursor = before();
        let _ = refresh();
        let source = crate::features::run_view::capture(app);
        async move {
            if !shown {
                return (identity, None);
            }
            let result = match &source.connection.endpoint {
                Ok(endpoint) => endpoint.tasks(cursor).await,
                Err(e) => Err(e.clone()),
            };
            (
                identity,
                Some(if source.runtime_current() {
                    result
                } else {
                    Err(ClientError::StaleContext)
                }),
            )
        }
    });
    use_future(move || async move {
        loop {
            futures_timer::Delay::new(std::time::Duration::from_secs(2)).await;
            if *open.peek() {
                refresh += 1;
            }
        }
    });
    let result = page()
        .filter(|(identity, _)| identity == &view())
        .and_then(|(_, r)| r);
    rsx! {
        Div { class:"shrink-0 border-b border-kanto-border",
            Button {r#type:"button",class:"min-h-9 px-4 text-xs text-kanto-secondary hover:bg-kanto-hover",aria_expanded:open(),onclick:move |_|open.toggle(),if open(){"Close tasks"}else{"Tasks"}}
            section {class:if open(){"max-h-[50vh] overflow-y-auto px-4 pb-3"}else{"hidden"},inert:if open(){None}else{Some("")},aria_label:"Background tasks",
                create::Create {app,on_created:move |id|{selected.set(Some(id));before.set(None);refresh+=1;}}
                Div {class:"flex flex-wrap gap-2 text-xs",
                    Button {class:"min-h-9 px-2 underline",onclick:move |_|{before.set(None);refresh+=1;},"Refresh newest tasks"}
                    if selected().is_some(){Button {class:"min-h-9 px-2",onclick:move |_|selected.set(None),"Close task details"}}
                }
                match result {
                    None=>rsx!{p {class:"text-xs text-kanto-muted","Task status is loaded when this panel is open."}},
                    Some(Err(error))=>rsx!{p {role:"alert",class:"text-xs text-kanto-danger","Tasks unavailable: {error}"}},
                    Some(Ok(page))=>rsx!{
                        if page.tasks.is_empty(){p {class:"text-xs text-kanto-muted","No tasks yet."}}
                        for task in page.tasks {
                            Button {key:"{task.handle.task_id}",class:"flex min-h-10 w-full items-start gap-3 border-b border-kanto-border py-2 text-left text-xs",aria_pressed:selected()==Some(task.handle.task_id),onclick:move |_|selected.set(Some(task.handle.task_id)),
                                span {class:"shrink-0 text-kanto-muted","#{task.handle.task_id} · attempt {task.execution_status:?}"}
                                span {class:"min-w-0 whitespace-pre-wrap break-words","{task.objective_preview}" if task.objective_truncated{"…"}}
                            }
                        }
                        if let Some(cursor)=page.next_before {Button {class:"min-h-9 px-2 text-xs underline",onclick:move |_|before.set(Some(cursor)),"Older tasks"}}
                    },
                }
                inspect::Inspect {app,selected,refresh,on_load_chat,open}
            }
        }
    }
}
