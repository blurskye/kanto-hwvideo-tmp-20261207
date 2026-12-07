//! Models: the pools the daemon routes requests through, and the page of one pool (the mock's
//! PoolsPanel). A saved pool saves as you go: its pickers and switches at once, its name and
//! "Requests at once" after a pause. A new pool waits for Add pool. Its accounts are its routes,
//! each with the model it serves, on or off, a grip to reorder it and an X; Add account offers
//! the connected accounts that have the pool's model. Delete pool, in the page's menu, retires it.
//! Under the list, a model family on more than one connected account that no pool uses yet is
//! offered as a pool to create.
//!
//! The same model is the same `CatalogModelView.family` the provider inventory names, else the
//! same model id; nothing is guessed from the id.
//!
//! A route is a member account and its target in the alias chats pick the pool by (the alias
//! named as the pool). Routes keep the members' order and the targets follow it.

pub(super) mod defaults;

use super::detail::{self, Trail};
use super::layout::{
    self, add_row, card, compact_section, empty, group, input_at, outline_button, primary_button,
    remove_button, row, row_icon, row_text, select_with_hint, switch, SelectMenu,
};
use super::models::retry_read;
use super::schedules::chip;
use super::{modal, Page};
use crate::composer::input::{InputEvent, TextInput};
use crate::icons;
use crate::session::Session;
use crate::theme::{px, Theme, ROW, TEXT_BASE};
use gpui::{
    div, prelude::*, AnyElement, App, ClickEvent, Context, Div, Entity, FocusHandle, Focusable,
    FontWeight, KeyDownEvent, Render, SharedString, Subscription, Task, Window,
};
use kanto_client::connection::ClientError;
use kanto_client::providers::pools::PoolsConnection;
use kanto_contracts::providers::catalog::{AccountCatalog, CatalogModelView};
use kanto_contracts::providers::inventory::find_provider;
use kanto_contracts::providers::pools::{
    AliasDraft, CapabilityRequirements, ListPools, PoolDraft, PoolLimits, PoolMember, PoolPage,
    PoolRevision, PoolView, SavePool, TargetDraft,
};
use kanto_contracts::providers::usage::reporting::ResetPolicy;
use kanto_frontend_shared::presentation::pools as rules;
use std::collections::HashSet;
use std::time::Duration;

const SAVE_ERROR: &str = "Couldn't save pool";
const DELETE_ERROR: &str = "Couldn't delete pool";
const CHANGED: &str = "This pool changed elsewhere.";
/// Typing saves after this pause, as the mock's autosave.
const TYPING_PAUSE: Duration = Duration::from_millis(600);
/// How long "Saved" shows after a change lands.
const SAVED_FOR: Duration = Duration::from_millis(1600);
/// "Use a saved reset", in the mock's order.
const RESETS: [ResetPolicy; 3] = [
    ResetPolicy::ManualOnly,
    ResetPolicy::OnAccountExhaustion,
    ResetPolicy::OnPoolExhaustion,
];

/// The one menu or picker open on the pool's page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Open {
    Menu,
    Add,
    Model(usize),
    Strategy,
    Alternates,
    Reset,
}

/// A pool's page: the saved pool, the draft the controls change, and the fields typed into.
struct Editor {
    /// None while the pool is new.
    base: Option<PoolView>,
    draft: PoolDraft,
    name: Entity<TextInput>,
    concurrency: Entity<TextInput>,
    /// One per route, so a focused grip takes the arrow keys.
    grips: Vec<FocusHandle>,
    _inputs: [Subscription; 2],
    /// Typing waiting for its pause.
    pause: Option<Task<()>>,
    saving: bool,
    /// A change made while a save was on its way, sent when it lands.
    again: bool,
    saved: Option<Task<()>>,
    /// The problem last said, so a pool that can't save says so once.
    told: Option<&'static str>,
    open: Option<Open>,
    confirm_delete: bool,
    deleting: bool,
    confirming_discard: bool,
}

#[derive(Clone, Copy, Default)]
enum ReadStatus {
    #[default]
    Loading,
    Ready,
    Failed,
}

/// A route on its way to another place in the list.
#[derive(Clone)]
struct DraggedRoute {
    index: usize,
    title: SharedString,
    theme: Theme,
}

impl Render for DraggedRoute {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .h(px(44.))
            .min_w(px(220.))
            .px(px(16.))
            .flex()
            .items_center()
            .rounded(px(10.))
            .bg(self.theme.panel)
            .border_1()
            .border_color(self.theme.line_strong)
            .shadow(vec![gpui::BoxShadow {
                color: gpui::hsla(0., 0., 0., 0.28),
                offset: gpui::point(px(0.), px(10.)),
                blur_radius: px(28.),
                spread_radius: px(0.),
            }])
            .text_size(px(TEXT_BASE))
            .font_weight(FontWeight::MEDIUM)
            .text_color(self.theme.text)
            .child(self.title.clone())
    }
}

/// The Models page's pools part: the pools the daemon holds, and the page of one of them.
pub struct PoolsPage {
    session: Session,
    focus: FocusHandle,
    trail: Entity<Trail>,
    pools: Option<PoolPage>,
    pool_after: Option<String>,
    requested_after: Option<String>,
    pool_status: ReadStatus,
    pool_read: Option<Task<()>>,
    pool_read_pending: bool,
    pool_read_superseded: bool,
    defaults: Entity<defaults::DefaultsPanel>,
    /// Every account's models with the account's name, as the Models page read them.
    catalogs: Vec<(AccountCatalog, String)>,
    editor: Option<Editor>,
    /// The pool whose row switch is saving; one at a time, as each save checks the revision.
    toggling: Option<String>,
}

impl PoolsPage {
    pub(super) fn defaults_section(&self) -> Div {
        super::layout::group("Default for new chats", self.defaults.clone())
    }

    /// Reads the page's daemon data again. The settings window calls this each time the page opens.
    pub fn on_open(&mut self, cx: &mut Context<Self>) {
        self.reload(cx);
        self.refresh_configuration(cx);
    }

    pub fn new(session: Session, trail: Entity<Trail>, cx: &mut Context<Self>) -> Self {
        let defaults = cx.new(|cx| defaults::DefaultsPanel::new(session.clone(), cx));
        Self {
            session,
            focus: cx.focus_handle(),
            trail,
            pools: None,
            pool_after: None,
            requested_after: None,
            pool_status: ReadStatus::default(),
            pool_read: None,
            pool_read_pending: false,
            pool_read_superseded: false,
            defaults,
            catalogs: Vec::new(),
            editor: None,
            toggling: None,
        }
    }

    pub(super) fn refresh_configuration(&mut self, cx: &mut Context<Self>) {
        self.defaults
            .update(cx, |page, cx| page.read_configuration(cx));
    }

    /// Every account's models, for the defaults and for a pool's routes. None keeps what the
    /// page had: a read that came back short doesn't empty the menus.
    pub(super) fn apply_catalogs(
        &mut self,
        catalogs: Option<Vec<(AccountCatalog, String)>>,
        cx: &mut Context<Self>,
    ) {
        if let Some(catalogs) = &catalogs {
            self.catalogs = catalogs.clone();
        }
        self.defaults
            .update(cx, |page, cx| page.apply_catalogs(catalogs, cx));
        cx.notify();
    }

    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        self.read_pools(self.requested_after.clone(), cx);
    }

    fn read_pools(&mut self, after: Option<String>, cx: &mut Context<Self>) {
        self.requested_after = after.clone();
        if self.pool_read.is_some() {
            self.pool_read_pending = true;
            self.pool_read_superseded = true;
            return;
        }
        self.pool_status = ReadStatus::Loading;
        let request = ListPools {
            after: after.clone(),
            ..ListPools::default()
        };
        let connection = self.session.connection.clone();
        let read = crate::net::spawn(cx, async move {
            retry_read(|| connection.list_pools(request.clone())).await
        });
        self.pool_read = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            this.update(cx, |page, cx| page.finish_pool_read(after, result, cx))
                .ok();
        }));
        cx.notify();
    }

    fn finish_pool_read(
        &mut self,
        after: Option<String>,
        result: Result<PoolPage, ClientError>,
        cx: &mut Context<Self>,
    ) {
        self.pool_read = None;
        if !std::mem::take(&mut self.pool_read_superseded) {
            self.pool_status = match result {
                Ok(pools) => {
                    self.pool_after = after;
                    self.pools = Some(pools);
                    ReadStatus::Ready
                }
                Err(_) => ReadStatus::Failed,
            };
            cx.notify();
        }
        if std::mem::take(&mut self.pool_read_pending) {
            self.reload(cx);
        }
    }

    /// Puts a pool into the list, replacing an older copy of it.
    fn publish(&mut self, view: PoolView) {
        // The in-flight list may predate this acknowledged state.
        self.pool_read_superseded = self.pool_read.is_some();
        let Some(page) = &mut self.pools else {
            return;
        };
        let pools = &mut page.pools;
        match pools.iter_mut().find(|pool| pool.id == view.id) {
            Some(existing) if existing.revision <= view.revision => *existing = view,
            Some(_) => {}
            None => pools.push(view),
        }
    }

    /// The listed pools other than the open one, for the name check.
    fn others(&self) -> Vec<PoolView> {
        let open = self
            .editor
            .as_ref()
            .and_then(|editor| editor.base.as_ref())
            .map(|base| base.id.clone());
        self.pools
            .iter()
            .flat_map(|page| page.pools.iter())
            .filter(|pool| !pool.retired && Some(&pool.id) != open.as_ref())
            .cloned()
            .collect()
    }

    /// Opens a saved pool's page, or a new pool's when there is none.
    fn open(&mut self, base: Option<PoolView>, cx: &mut Context<Self>) {
        let draft = base
            .as_ref()
            .map(|pool| pool.configuration.clone())
            .unwrap_or_else(new_draft);
        self.open_draft(base, draft, cx);
    }

    /// A suggestion's Create: the new pool as suggested, added at once as the mock's. A pool
    /// that can't be added stays open with its toast.
    fn create_suggestion(&mut self, draft: PoolDraft, cx: &mut Context<Self>) {
        self.open_draft(None, draft, cx);
        self.create(cx);
    }

    fn open_draft(&mut self, base: Option<PoolView>, draft: PoolDraft, cx: &mut Context<Self>) {
        let name = cx.new(|cx| TextInput::new(cx, "Opus 5.5", false, false).faint_placeholder());
        let concurrency =
            cx.new(|cx| TextInput::new(cx, "1 to 256", false, false).faint_placeholder());
        name.update(cx, |input, cx| input.set_text(&draft.label, cx));
        concurrency.update(cx, |input, cx| {
            input.set_text(&draft.limits.concurrent_operations.to_string(), cx)
        });
        let inputs = [
            cx.subscribe(&name, |page, _, event: &InputEvent, cx| match event {
                InputEvent::Changed => page.typed_name(cx),
                InputEvent::Submit => page.flush(cx),
                _ => {}
            }),
            cx.subscribe(
                &concurrency,
                |page, _, event: &InputEvent, cx| match event {
                    InputEvent::Changed => page.typed(cx),
                    InputEvent::Submit => page.flush(cx),
                    _ => {}
                },
            ),
        ];
        let title = match &base {
            Some(pool) => pool.configuration.label.clone(),
            None => "New pool".to_owned(),
        };
        self.trail.update(cx, |trail, cx| {
            if trail.on(Page::Models).next().is_some() {
                trail.rename(Page::Models, title, cx);
            } else {
                trail.open(Page::Models, title, cx);
            }
        });
        let grips = draft.members.iter().map(|_| cx.focus_handle()).collect();
        self.editor = Some(Editor {
            base,
            draft,
            name,
            concurrency,
            grips,
            _inputs: inputs,
            pause: None,
            saving: false,
            again: false,
            saved: None,
            told: None,
            open: None,
            confirm_delete: false,
            deleting: false,
            confirming_discard: false,
        });
        cx.notify();
    }

    /// A new pool with something in it has something to lose; a saved one saves as it goes.
    pub(super) fn dirty(&self, cx: &App) -> bool {
        self.editor.as_ref().is_some_and(|editor| {
            editor.base.is_none()
                && (!editor.draft.members.is_empty()
                    || !editor.name.read(cx).text().trim().is_empty())
        })
    }

    /// Leaving the page: a saved pool saves what was typed; a new one with something in it asks.
    pub(super) fn request_close(&mut self, destination: Option<Page>, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else {
            self.close(false, cx);
            return;
        };
        if editor.base.is_some() {
            self.flush(cx);
            self.close(false, cx);
        } else if self.dirty(cx) {
            if let Some(editor) = &mut self.editor {
                editor.confirming_discard = true;
            }
            self.trail
                .update(cx, |trail, _| trail.set_discard_destination(destination));
            cx.notify();
        } else {
            self.close(false, cx);
        }
    }

    fn close(&mut self, discard: bool, cx: &mut Context<Self>) {
        self.editor = None;
        self.trail.update(cx, |trail, cx| {
            if discard {
                trail.discard(Page::Models, cx);
            } else {
                trail.close(Page::Models, cx);
            }
        });
        cx.notify();
    }

    /// A row's switch: turns the pool on or off at once, and reads the pools again after.
    fn set_paused(&mut self, id: &str, paused: bool, cx: &mut Context<Self>) {
        if self.toggling.is_some() {
            return;
        }
        let Some(pool) = self
            .pools
            .as_mut()
            .and_then(|page| page.pools.iter_mut().find(|pool| pool.id == id))
            .filter(|pool| !pool.retired && pool.configuration.paused != paused)
        else {
            return;
        };
        let mut draft = pool.configuration.clone();
        draft.paused = paused;
        let request = SavePool {
            pool_id: Some(pool.id.clone()),
            expected_revision: pool.revision,
            draft,
        };
        // The switch moves now; the read after the save puts it back if the save failed.
        pool.configuration.paused = paused;
        self.toggling = Some(id.to_owned());
        let connection = self.session.connection.clone();
        crate::net::run_owned(
            cx,
            async move { connection.save_pool(request).await },
            |page, result: Result<PoolView, ClientError>, cx| {
                page.toggling = None;
                if result.is_err() {
                    crate::toast::show(SAVE_ERROR, cx);
                }
                page.reload(cx);
                cx.notify();
            },
        )
        .detach();
        cx.notify();
    }

    /// The name changed: the draft takes it now, and a saved pool saves after the pause.
    fn typed_name(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.editor {
            let name = editor.name.read(cx).text().to_owned();
            rename(&mut editor.draft, &name);
        }
        self.typed(cx);
    }

    /// Typing saves a saved pool after a pause.
    fn typed(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_mut().filter(|editor| editor.base.is_some()) else {
            cx.notify();
            return;
        };
        editor.pause = Some(cx.spawn(async move |page, cx| {
            cx.background_executor().timer(TYPING_PAUSE).await;
            let _ = page.update(cx, |page, cx| {
                if let Some(editor) = &mut page.editor {
                    editor.pause = None;
                }
                page.save(cx);
            });
        }));
        cx.notify();
    }

    /// Saves typing that is still waiting for its pause.
    fn flush(&mut self, cx: &mut Context<Self>) {
        if self
            .editor
            .as_mut()
            .is_some_and(|editor| editor.pause.take().is_some())
        {
            self.save(cx);
        }
    }

    /// A pick, a switch or a move changed the draft: a saved pool saves now.
    fn changed(&mut self, change: impl FnOnce(&mut PoolDraft), cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_mut().filter(|editor| !editor.deleting) else {
            return;
        };
        change(&mut editor.draft);
        let routes = editor.draft.members.len();
        while editor.grips.len() < routes {
            editor.grips.push(cx.focus_handle());
        }
        editor.grips.truncate(routes);
        editor.open = None;
        if editor.base.is_some() {
            // Typing still waiting goes with this save.
            editor.pause = None;
            self.save(cx);
        }
        cx.notify();
    }

    /// Sends a saved pool's draft under the revision it was read at. A draft that can't be saved
    /// as it is says why once and keeps the saved pool.
    fn save(&mut self, cx: &mut Context<Self>) {
        let others = self.others();
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        let Some(base) = editor.base.clone() else {
            return;
        };
        if editor.saving || editor.deleting {
            editor.again = true;
            return;
        }
        take_concurrency(&mut editor.draft, editor.concurrency.read(cx).text());
        if let Some(problem) = problem(&self.catalogs, &editor.draft, &others) {
            if editor.told != Some(problem) {
                editor.told = Some(problem);
                crate::toast::show(problem, cx);
            }
            return;
        }
        editor.told = None;
        if editor.draft == base.configuration {
            return;
        }
        let sent = editor.draft.clone();
        editor.saving = true;
        let request = SavePool {
            pool_id: Some(base.id.clone()),
            expected_revision: base.revision,
            draft: sent.clone(),
        };
        let id = base.id;
        let connection = self.session.connection.clone();
        crate::net::run_owned(
            cx,
            async move { connection.save_pool(request).await },
            move |page, result, cx| page.finish_save(id.clone(), sent.clone(), result, cx),
        )
        .detach();
        cx.notify();
    }

    fn finish_save(
        &mut self,
        id: String,
        sent: PoolDraft,
        result: Result<PoolView, ClientError>,
        cx: &mut Context<Self>,
    ) {
        let open = self
            .editor
            .as_ref()
            .is_some_and(|editor| editor.base.as_ref().is_some_and(|base| base.id == id));
        match result {
            Ok(view) => {
                self.publish(view.clone());
                if let Some(editor) = self.editor.as_mut().filter(|_| open) {
                    editor.saving = false;
                    let renamed = editor
                        .base
                        .as_ref()
                        .is_some_and(|base| base.configuration.label != view.configuration.label);
                    // What changed while this was on its way stays, with the daemon's ids.
                    if editor.draft == sent {
                        editor.draft = view.configuration.clone();
                    } else {
                        take_ids(&mut editor.draft, &view.configuration);
                    }
                    let label = view.configuration.label.clone();
                    editor.base = Some(view);
                    editor.saved = Some(cx.spawn(async move |page, cx| {
                        cx.background_executor().timer(SAVED_FOR).await;
                        let _ = page.update(cx, |page, cx| {
                            if let Some(editor) = &mut page.editor {
                                editor.saved = None;
                            }
                            cx.notify();
                        });
                    }));
                    let again = std::mem::take(&mut editor.again);
                    let waiting = editor.pause.is_some();
                    if renamed {
                        self.trail
                            .update(cx, |trail, cx| trail.rename(Page::Models, label, cx));
                    }
                    if again && !waiting {
                        self.save(cx);
                    }
                }
            }
            Err(error) => {
                if let Some(editor) = self.editor.as_mut().filter(|_| open) {
                    editor.saving = false;
                    editor.again = false;
                }
                if error == ClientError::Conflict && open {
                    // The saved pool wins: it replaces the page.
                    crate::toast::show(CHANGED, cx);
                    self.load_saved(id, cx);
                } else {
                    crate::toast::show(SAVE_ERROR, cx);
                }
            }
        }
        cx.notify();
    }

    /// Reads the open pool again and shows it as saved.
    fn load_saved(&mut self, id: String, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        crate::net::run_owned(
            cx,
            async move { retry_read(|| connection.load_pool(id.clone())).await },
            |page, result: Result<PoolView, ClientError>, cx| {
                let Ok(view) = result else {
                    return;
                };
                let open = page.editor.as_ref().is_some_and(|editor| {
                    editor.base.as_ref().is_some_and(|base| base.id == view.id)
                });
                page.publish(view.clone());
                if open {
                    page.open(Some(view), cx);
                }
            },
        )
        .detach();
    }

    /// Add pool: saves the new pool and goes back to the list.
    fn create(&mut self, cx: &mut Context<Self>) {
        let others = self.others();
        let Some(editor) = self
            .editor
            .as_mut()
            .filter(|editor| editor.base.is_none() && !editor.saving)
        else {
            return;
        };
        take_concurrency(&mut editor.draft, editor.concurrency.read(cx).text());
        if let Some(problem) = problem(&self.catalogs, &editor.draft, &others) {
            crate::toast::show(problem, cx);
            return;
        }
        editor.saving = true;
        let request = SavePool {
            pool_id: None,
            expected_revision: 0,
            draft: editor.draft.clone(),
        };
        let form = editor.name.clone();
        let connection = self.session.connection.clone();
        crate::net::run_owned(
            cx,
            async move { connection.save_pool(request).await },
            move |page, result: Result<PoolView, ClientError>, cx| {
                let open = page
                    .editor
                    .as_ref()
                    .is_some_and(|editor| editor.name == form);
                match result {
                    Ok(view) => {
                        page.publish(view);
                        if open {
                            page.close(false, cx);
                        }
                        page.reload(cx);
                    }
                    Err(_) => {
                        if let Some(editor) = page.editor.as_mut().filter(|_| open) {
                            editor.saving = false;
                        }
                        crate::toast::show(SAVE_ERROR, cx);
                    }
                }
                cx.notify();
            },
        )
        .detach();
        cx.notify();
    }

    /// Delete pool: retires it, so chats using it pick another model.
    fn delete(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self
            .editor
            .as_mut()
            .filter(|editor| !editor.deleting && !editor.saving)
        else {
            return;
        };
        let Some(base) = editor.base.clone() else {
            return;
        };
        editor.pause = None;
        editor.deleting = true;
        let request = PoolRevision {
            pool_id: base.id.clone(),
            expected_revision: base.revision,
        };
        let connection = self.session.connection.clone();
        crate::net::run_owned(
            cx,
            async move { connection.retire_pool(request).await },
            move |page, result: Result<PoolView, ClientError>, cx| {
                let open = page.editor.as_ref().is_some_and(|editor| {
                    editor.base.as_ref().is_some_and(|open| open.id == base.id)
                });
                match result {
                    Ok(view) => {
                        page.publish(view);
                        if open {
                            page.close(false, cx);
                        }
                    }
                    Err(_) => {
                        if let Some(editor) = page.editor.as_mut().filter(|_| open) {
                            editor.deleting = false;
                            editor.confirm_delete = false;
                        }
                        crate::toast::show(DELETE_ERROR, cx);
                    }
                }
                cx.notify();
            },
        )
        .detach();
        cx.notify();
    }

    fn cancel_delete(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.as_mut().filter(|editor| !editor.deleting) {
            editor.confirm_delete = false;
            cx.notify();
        }
    }

    /// Opens or closes a menu or picker; opening one closes any other.
    fn set_open(&mut self, open: Open, on: bool, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.editor {
            if on {
                editor.open = Some(open);
            } else if editor.open == Some(open) {
                editor.open = None;
            }
            cx.notify();
        }
    }

    fn toggle(&mut self, open: Open, cx: &mut Context<Self>) {
        let on = self
            .editor
            .as_ref()
            .is_some_and(|editor| editor.open != Some(open));
        self.set_open(open, on, cx);
    }

    /// Escape closes the open menu or dialog before the page.
    pub(super) fn dismiss_dialog(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(editor) = self.editor.as_mut().filter(|editor| !editor.deleting) else {
            return false;
        };
        let closed = editor.open.take().is_some() || std::mem::take(&mut editor.confirm_delete);
        if closed {
            cx.notify();
        }
        closed
    }

    /// Up and Down on a focused grip move its route, and the focus with it.
    fn grip_key(
        &mut self,
        index: usize,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let step: isize = match event.keystroke.key.as_str() {
            "up" => -1,
            "down" => 1,
            _ => return,
        };
        let routes = self
            .editor
            .as_ref()
            .map_or(0, |editor| editor.draft.members.len());
        let Some(to) = index.checked_add_signed(step).filter(|to| *to < routes) else {
            return;
        };
        cx.stop_propagation();
        self.changed(|draft| move_route(draft, index, to), cx);
        if let Some(grip) = self.editor.as_ref().and_then(|editor| editor.grips.get(to)) {
            window.focus(grip);
        }
    }

    /// Adds an account as a route, serving the model picked for it.
    fn add(&mut self, catalog: usize, model: usize, cx: &mut Context<Self>) {
        let Some((catalog, _)) = self.catalogs.get(catalog).cloned() else {
            return;
        };
        let Some(model) = catalog.models.get(model).cloned() else {
            return;
        };
        self.changed(|draft| add_route(draft, &catalog, &model), cx);
    }

    fn pick_model(&mut self, index: usize, catalog: usize, model: usize, cx: &mut Context<Self>) {
        let Some(model) = self
            .catalogs
            .get(catalog)
            .and_then(|(catalog, _)| catalog.models.get(model))
            .cloned()
        else {
            return;
        };
        self.changed(|draft| set_model(draft, index, &model), cx);
    }

    fn account_name(&self, member: &PoolMember) -> String {
        self.catalog_of(member)
            .map(|at| self.catalogs[at].1.clone())
            .filter(|label| !label.is_empty())
            .unwrap_or_else(|| member.account_id.clone())
    }

    /// The place of a route's account among the catalogs.
    fn catalog_of(&self, member: &PoolMember) -> Option<usize> {
        self.catalogs.iter().position(|(catalog, _)| {
            catalog.provider_id == member.provider_id && catalog.account_id == member.account_id
        })
    }

    /// What Add account offers: each connected account not in the pool that has the pool's
    /// model, with that model (any chat model while the pool has none).
    fn addable(&self, draft: &PoolDraft) -> Vec<(usize, usize)> {
        let family = pool_family(&self.catalogs, draft, None);
        self.catalogs
            .iter()
            .enumerate()
            .filter(|(_, (catalog, _))| {
                !draft.members.iter().any(|member| {
                    member.provider_id == catalog.provider_id
                        && member.account_id == catalog.account_id
                })
            })
            .filter_map(|(at, (catalog, _))| {
                choices(catalog, family).first().map(|model| (at, *model))
            })
            .collect()
    }
}

/// A new pool, with the mock's routing defaults.
fn new_draft() -> PoolDraft {
    PoolDraft {
        max_alternates: 1,
        limits: PoolLimits {
            concurrent_operations: 4,
            ..PoolLimits::default()
        },
        ..PoolDraft::default()
    }
}

/// The mock's poolSlug: lowercase letters and digits, anything else one hyphen between them,
/// at most 80 long.
fn pool_slug(name: &str) -> String {
    let mut slug = String::new();
    for c in name.trim().to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            slug.push(c);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_end_matches('-');
    slug[..slug.len().min(80)].trim_end_matches('-').to_owned()
}

/// Which models count as the same model: the family the provider inventory names, else the
/// exact model id.
fn family_of(model: &CatalogModelView) -> &str {
    model.family.as_deref().unwrap_or(&model.id)
}

/// A route's model family, from its account's models; None while that account or model isn't
/// among the read catalogs.
fn target_family<'a>(
    catalogs: &'a [(AccountCatalog, String)],
    target: &TargetDraft,
) -> Option<&'a str> {
    catalogs
        .iter()
        .find(|(catalog, _)| {
            catalog.provider_id == target.provider_id && catalog.account_id == target.account_id
        })
        .and_then(|(catalog, _)| {
            catalog
                .models
                .iter()
                .find(|model| model.id == target.model_id)
        })
        .map(family_of)
}

fn same_account(target: &TargetDraft, member: &PoolMember) -> bool {
    target.provider_id == member.provider_id && target.account_id == member.account_id
}

/// The alias chats pick the pool by: the one named as the pool, else its first.
fn main_alias(draft: &PoolDraft) -> Option<usize> {
    draft
        .aliases
        .iter()
        .position(|alias| alias.slug == draft.slug)
        .or_else(|| (!draft.aliases.is_empty()).then_some(0))
}

/// The model a route serves.
fn route_model<'a>(draft: &'a PoolDraft, member: &PoolMember) -> Option<&'a TargetDraft> {
    main_alias(draft).and_then(|at| {
        draft.aliases[at]
            .targets
            .iter()
            .find(|target| same_account(target, member))
    })
}

/// The model family the pool's routes use, leaving out the route at `except`.
fn pool_family<'a>(
    catalogs: &'a [(AccountCatalog, String)],
    draft: &PoolDraft,
    except: Option<usize>,
) -> Option<&'a str> {
    draft
        .members
        .iter()
        .enumerate()
        .filter(|(at, _)| Some(*at) != except)
        .filter_map(|(_, member)| route_model(draft, member))
        .find_map(|target| target_family(catalogs, target))
}

/// An account's chat models, only the pool's model family when it has one.
fn choices(catalog: &AccountCatalog, pool: Option<&str>) -> Vec<usize> {
    catalog
        .models
        .iter()
        .enumerate()
        .filter(|(_, model)| {
            model.is_conversation() && pool.is_none_or(|wanted| family_of(model) == wanted)
        })
        .map(|(at, _)| at)
        .collect()
}

/// Puts each alias's targets in route order. The daemon tries routes of one priority in the
/// order they are listed, so the order is the routing.
fn follow_routes(draft: &mut PoolDraft) {
    let members = draft.members.clone();
    let rank = |target: &TargetDraft| {
        members
            .iter()
            .position(|member| same_account(target, member))
            .unwrap_or(usize::MAX)
    };
    for alias in &mut draft.aliases {
        alias.targets.sort_by_key(|target| rank(target));
    }
}

/// Sets the model a route serves, making the pool's alias when it has none.
fn set_model(draft: &mut PoolDraft, index: usize, model: &CatalogModelView) {
    let Some(member) = draft.members.get(index).cloned() else {
        return;
    };
    let at = match main_alias(draft) {
        Some(at) => at,
        None => {
            draft.aliases.push(AliasDraft {
                id: None,
                slug: draft.slug.clone(),
                label: draft.label.clone(),
                declared_identity: model.id.clone(),
                requirements: CapabilityRequirements::default(),
                targets: Vec::new(),
            });
            draft.aliases.len() - 1
        }
    };
    let alias = &mut draft.aliases[at];
    let target = TargetDraft {
        id: None,
        provider_id: member.provider_id.clone(),
        account_id: member.account_id.clone(),
        model_id: model.id.clone(),
        protocol: model.protocol.clone(),
        enabled: true,
        priority: None,
        weight: None,
    };
    match alias
        .targets
        .iter_mut()
        .find(|existing| same_account(existing, &member))
    {
        Some(existing) if existing.model_id == model.id => {}
        Some(existing) => *existing = target,
        None => alias.targets.push(target),
    }
    if alias.targets.len() == 1 {
        alias.declared_identity = model.id.clone();
    }
    follow_routes(draft);
}

/// Adds an account as the pool's last route.
fn add_route(draft: &mut PoolDraft, catalog: &AccountCatalog, model: &CatalogModelView) {
    draft.members.push(PoolMember {
        provider_id: catalog.provider_id.clone(),
        account_id: catalog.account_id.clone(),
        enabled: true,
        priority: 0,
        weight: 1,
    });
    let index = draft.members.len() - 1;
    set_model(draft, index, model);
}

/// Removes a route, its targets, and any alias left with none.
fn remove_route(draft: &mut PoolDraft, index: usize) {
    if index >= draft.members.len() {
        return;
    }
    let member = draft.members.remove(index);
    for alias in &mut draft.aliases {
        alias
            .targets
            .retain(|target| !same_account(target, &member));
    }
    draft.aliases.retain(|alias| !alias.targets.is_empty());
}

fn move_route(draft: &mut PoolDraft, from: usize, to: usize) {
    if from == to || from >= draft.members.len() || to >= draft.members.len() {
        return;
    }
    let member = draft.members.remove(from);
    draft.members.insert(to, member);
    follow_routes(draft);
}

/// The pool's name, and the name chats pick it by while that still follows the name.
fn rename(draft: &mut PoolDraft, name: &str) {
    let name = name.trim();
    let old = draft.slug.clone();
    if draft.slug.is_empty() || draft.slug == pool_slug(&draft.label) {
        draft.slug = pool_slug(name);
    }
    for alias in draft.aliases.iter_mut().filter(|alias| alias.slug == old) {
        alias.slug = draft.slug.clone();
        alias.label = name.to_owned();
    }
    draft.label = name.to_owned();
}

/// "Requests at once" as typed, kept to 1 to 256; text that isn't a number keeps what was saved.
fn take_concurrency(draft: &mut PoolDraft, text: &str) {
    if let Ok(value) = text.trim().parse::<i64>() {
        draft.limits.concurrent_operations = value.clamp(1, 256) as u16;
    }
}

/// Gives the aliases and targets this draft holds without an id the daemon's ids for them.
fn take_ids(draft: &mut PoolDraft, saved: &PoolDraft) {
    for alias in &mut draft.aliases {
        let Some(known) = saved.aliases.iter().find(|known| known.slug == alias.slug) else {
            continue;
        };
        if alias.id.is_none() {
            alias.id = known.id.clone();
        }
        for target in alias
            .targets
            .iter_mut()
            .filter(|target| target.id.is_none())
        {
            target.id = known
                .targets
                .iter()
                .find(|other| {
                    other.provider_id == target.provider_id
                        && other.account_id == target.account_id
                        && other.model_id == target.model_id
                })
                .and_then(|other| other.id.clone());
        }
    }
}

/// The mock's poolSuggestions: each model family on more than one connected account that no
/// pool routes to yet, named as its first model, one route per account.
fn suggestions(catalogs: &[(AccountCatalog, String)], pools: &[PoolView]) -> Vec<PoolDraft> {
    let covered = pools
        .iter()
        .filter(|pool| !pool.retired)
        .flat_map(|pool| pool.configuration.aliases.iter())
        .flat_map(|alias| alias.targets.iter())
        .filter_map(|target| target_family(catalogs, target))
        .collect::<HashSet<_>>();
    let mut groups: Vec<(&str, PoolDraft)> = Vec::new();
    for (catalog, _) in catalogs {
        for model in catalog
            .models
            .iter()
            .filter(|model| model.is_conversation())
        {
            let family = family_of(model);
            if covered.contains(family) {
                continue;
            }
            let at = match groups.iter().position(|(known, _)| *known == family) {
                Some(at) => at,
                None => {
                    let mut draft = new_draft();
                    rename(
                        &mut draft,
                        model.label.strip_prefix("Claude ").unwrap_or(&model.label),
                    );
                    groups.push((family, draft));
                    groups.len() - 1
                }
            };
            let draft = &mut groups[at].1;
            let on = draft.members.iter().any(|member| {
                member.provider_id == catalog.provider_id && member.account_id == catalog.account_id
            });
            if !on {
                add_route(draft, catalog, model);
            }
        }
    }
    groups
        .into_iter()
        .map(|(_, draft)| draft)
        .filter(|draft| draft.members.len() > 1)
        .collect()
}

/// Why the pool can't be saved as it is, in the mock's words. Routes whose model isn't among
/// the read catalogs are left out of the same-model check; with none read, ids must match.
fn problem(
    catalogs: &[(AccountCatalog, String)],
    draft: &PoolDraft,
    others: &[PoolView],
) -> Option<&'static str> {
    if draft.label.trim().is_empty() {
        return Some("Enter a name.");
    }
    if draft.slug.is_empty() {
        return Some("Use letters or numbers in the name.");
    }
    if others
        .iter()
        .any(|pool| pool.configuration.slug == draft.slug)
    {
        return Some("Another pool already has this name.");
    }
    if draft.members.is_empty() {
        return Some("Add a route.");
    }
    let mut families = HashSet::new();
    let mut ids = HashSet::new();
    for member in &draft.members {
        let Some(target) = route_model(draft, member) else {
            return Some("Choose a model from that account.");
        };
        ids.insert(target.model_id.as_str());
        families.extend(target_family(catalogs, target));
    }
    let mixed = if families.is_empty() {
        ids.len() > 1
    } else {
        families.len() > 1
    };
    mixed.then_some("Every route must use the same model.")
}

fn provider_name(provider: &str) -> String {
    find_provider(provider).map_or_else(|| provider.to_owned(), |found| found.label.to_owned())
}

fn count_of(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

impl Render for PoolsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        if let Some(editor) = self.editor.as_ref() {
            return div()
                .size_full()
                .track_focus(&self.focus)
                .child(self.pool_page(editor, theme, window, cx))
                .into_any_element();
        }
        compact_section("Pools", div(), self.pool_list(theme, cx), theme).into_any_element()
    }
}

impl PoolsPage {
    /// One row per pool; a click opens it. Deleted pools are left out.
    fn pool_list(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = card(theme);
        if let Some(page) = self.pools.as_ref() {
            let shown = page
                .pools
                .iter()
                .filter(|pool| !pool.retired)
                .collect::<Vec<_>>();
            if shown.is_empty() {
                let message = if self.pool_after.is_none() {
                    "No pools yet"
                } else {
                    "No pools on this page"
                };
                list = list.child(empty(message, theme).h(px(72.)).text_center());
            }
            for (index, pool) in shown.into_iter().enumerate() {
                list = list.child(self.pool_row(index, pool, theme, cx));
            }
        }
        let mut actions = div().flex().items_center().gap(px(8.)).p(px(8.));
        let mut show_actions = !matches!(self.pool_status, ReadStatus::Ready);
        match self.pool_status {
            ReadStatus::Loading => {
                actions = actions.child(crate::motion::loading("Loading pools", theme));
            }
            ReadStatus::Failed => {
                actions = actions
                    .child(
                        div()
                            .text_size(px(TEXT_BASE))
                            .text_color(theme.muted)
                            .child("Couldn't load pools."),
                    )
                    .child(
                        outline_button("retry-pools", "Retry", theme)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.reload(cx))),
                    );
            }
            ReadStatus::Ready => {}
        }
        if !matches!(self.pool_status, ReadStatus::Loading) {
            if self.pool_after.is_some() || self.requested_after.is_some() {
                show_actions = true;
                actions =
                    actions.child(outline_button("first-pools", "First page", theme).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.read_pools(None, cx)),
                    ));
            }
            if let Some(next) = self.pools.as_ref().and_then(|page| page.next_after.clone()) {
                show_actions = true;
                actions = actions.child(outline_button("next-pools", "Next page", theme).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.read_pools(Some(next.clone()), cx)
                    }),
                ));
            }
        }
        // Add pool is the card's last row, as in the mock.
        let add = add_row("new-pool", "Add pool", theme)
            .debug_selector(|| "Add pool".into())
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open(None, cx)));
        let list = list
            .when(show_actions, |list| list.child(actions))
            .child(add);
        let offered = self
            .pools
            .as_ref()
            .map(|page| suggestions(&self.catalogs, &page.pools))
            .unwrap_or_default();
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(list)
            .when(!offered.is_empty(), |column| {
                column.child(self.suggestion_card(offered, theme, cx))
            })
    }

    /// The mock's suggestions under the list: "<model> is on N accounts" and Create.
    fn suggestion_card(
        &self,
        offered: Vec<PoolDraft>,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut list = card(theme);
        let last = offered.len() - 1;
        for (index, draft) in offered.into_iter().enumerate() {
            let title = format!("{} is on {} accounts", draft.label, draft.members.len());
            list = list.child(
                row(theme, index == last)
                    .child(row_text(title, "", theme))
                    .child(
                        outline_button(("pool-suggestion", index), "Create", theme).on_click(
                            cx.listener(move |page, _: &ClickEvent, _, cx| {
                                page.create_suggestion(draft.clone(), cx)
                            }),
                        ),
                    ),
            );
        }
        list
    }

    fn pool_row(
        &self,
        index: usize,
        pool: &PoolView,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let config = &pool.configuration;
        let meta = count_of(config.members.len(), "account", "accounts");
        let id = pool.id.clone();
        let toggle_id = pool.id.clone();
        let paused = config.paused;
        row(theme, false)
            .id(("pool-row", index))
            .cursor_pointer()
            .hover(move |style| style.bg(theme.hover))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                let view = this
                    .pools
                    .as_ref()
                    .and_then(|page| page.pools.iter().find(|pool| pool.id == id))
                    .cloned();
                if let Some(view) = view {
                    this.open(Some(view), cx);
                }
            }))
            .child(row_icon(icons::SET_POOLS, theme))
            .child(row_text(&config.label, meta, theme))
            // The mock's row: its switch turns the pool on or off.
            .child(
                switch(("pool-on", index), !paused, theme).on_click(cx.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.set_paused(&toggle_id, !paused, cx);
                    },
                )),
            )
            .child(layout::chevron(theme))
    }

    /// The pool's page: its name, its accounts, its routing, and Add pool while it is new.
    fn pool_page(
        &self,
        editor: &Editor,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = div()
            .flex()
            .flex_col()
            .gap(px(24.))
            .child(self.pool_hero(editor, theme, window, cx))
            .child(group("Accounts", self.routes(editor, theme, cx)))
            .child(group("Routing", self.routing(editor, theme, cx)));
        let footer = editor
            .base
            .is_none()
            .then(|| self.create_bar(editor, theme, cx));
        let dialog = editor
            .confirm_delete
            .then(|| self.delete_dialog(editor, theme, window, cx));
        div()
            .size_full()
            .child(detail::view(body, footer, theme))
            .children(dialog)
            .into_any_element()
    }

    /// The layers mark, the name typed in place, what chats pick it as, then Saved, Paused and
    /// the menu.
    fn pool_hero(
        &self,
        editor: &Editor,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let focused = editor.name.focus_handle(cx).is_focused(window);
        let lead = div()
            .size(px(40.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(10.))
            .bg(theme.raised)
            .child(icons::icon(icons::KIT_LAYERS, px(20.), theme.secondary));
        let picked_as = (!editor.draft.slug.is_empty())
            .then(|| format!("Chats pick it as {}", editor.draft.slug));
        let name = div()
            .flex()
            .flex_col()
            .child(detail::hero_name(editor.name.clone(), focused, theme))
            .children(picked_as.map(|line| {
                div()
                    .text_size(px(13.))
                    .line_height(px(20.))
                    .text_color(theme.muted)
                    .child(line)
            }));
        let mut end = Vec::new();
        if editor.saved.is_some() {
            end.push(detail::saved_tick(theme).into_any_element());
        }
        if editor.draft.paused {
            end.push(chip("Paused", None, theme).into_any_element());
        }
        if editor.base.is_some() {
            end.push(self.pool_menu(editor, theme, cx));
        }
        detail::hero(Some(lead.into_any_element()), name, end)
    }

    fn pool_menu(&self, editor: &Editor, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let more = layout::icon_button("pool-menu", icons::MORE, "", theme)
            .border_color(gpui::transparent_black())
            .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.toggle(Open::Menu, cx)));
        let menu = (editor.open == Some(Open::Menu)).then(|| {
            crate::dropdown::surface(theme)
                .min_w(px(200.))
                .child(
                    crate::dropdown::row("pool-delete", theme)
                        .foreground(theme.danger, theme.danger, theme.danger)
                        .child(icons::icon(icons::KIT_TRASH, px(14.), theme.danger))
                        .child(crate::dropdown::label("Delete pool", None, theme))
                        .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                            if let Some(editor) = &mut page.editor {
                                editor.open = None;
                                editor.confirm_delete = true;
                                cx.notify();
                            }
                        })),
                )
                .into_any_element()
        });
        crate::dropdown::floating(
            more,
            menu,
            crate::dropdown::Placement::Below { end: true },
            px(4.),
            cx.listener(|page, _, _, cx| page.set_open(Open::Menu, false, cx)),
        )
    }

    /// The pool's accounts: one row per route, then Add account.
    fn routes(&self, editor: &Editor, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = card(theme);
        if editor.draft.members.is_empty() {
            list = list.child(empty("No accounts yet", theme));
        }
        for (index, member) in editor.draft.members.iter().enumerate() {
            list = list.child(self.route_row(editor, index, member, theme, cx));
        }
        list.child(self.add_account(editor, theme, cx))
    }

    /// A route: its grip, its provider's mark, the account and its provider, then its model, its
    /// switch and the X. Dropping another route on it puts that one here.
    fn route_row(
        &self,
        editor: &Editor,
        index: usize,
        member: &PoolMember,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let account = self.account_name(member);
        let provider = provider_name(&member.provider_id);
        let movable = editor.draft.members.len() > 1;
        let group_name = SharedString::from(format!("pool-route-{index}"));
        let grip = div()
            .id(("pool-grip", index))
            .absolute()
            .left(px(-2.))
            .top_0()
            .bottom_0()
            .w(px(20.))
            .flex()
            .items_center()
            .justify_center()
            .opacity(0.)
            .when(movable, |grip| {
                grip.opacity(0.45)
                    .group_hover(group_name.clone(), |style| style.opacity(1.))
                    .cursor_grab()
                    .when_some(editor.grips.get(index), |grip, focus| {
                        grip.track_focus(focus).focus(|style| style.opacity(1.))
                    })
                    .tooltip(crate::tooltip::text("Drag, or use the arrow keys"))
                    .on_drag(
                        DraggedRoute {
                            index,
                            title: account.clone().into(),
                            theme,
                        },
                        |route, _, _, cx| cx.new(|_| route.clone()),
                    )
                    .on_key_down(cx.listener(move |page, event: &KeyDownEvent, window, cx| {
                        page.grip_key(index, event, window, cx)
                    }))
            })
            .child(icons::icon(icons::KIT_GRIP, px(14.), theme.muted));
        let enabled = member.enabled;
        let line = row(theme, false)
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .size(px(16.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(super::providers::logo(&member.provider_id, theme)),
            )
            .child(row_text(account, provider, theme))
            .child(self.model_picker(editor, index, member, theme, cx))
            .child(
                switch(("pool-route-on", index), enabled, theme).on_click(cx.listener(
                    move |page, _: &ClickEvent, _, cx| {
                        page.changed(
                            |draft| {
                                if let Some(member) = draft.members.get_mut(index) {
                                    member.enabled = !enabled;
                                }
                            },
                            cx,
                        )
                    },
                )),
            )
            .child(
                remove_button(("pool-route-remove", index), theme)
                    .tooltip(crate::tooltip::text("Remove from pool"))
                    .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                        page.changed(|draft| remove_route(draft, index), cx)
                    })),
            );
        // The drop line sits on the row's top edge, so showing it moves nothing.
        div()
            .id(("pool-route", index))
            .group(group_name)
            .relative()
            .flex()
            .items_center()
            .mt(px(-2.))
            .border_t_2()
            .border_color(gpui::transparent_black())
            .drag_over::<DraggedRoute>(move |style, _, _, _| style.border_color(theme.secondary))
            .on_drop(cx.listener(move |page, dragged: &DraggedRoute, _, cx| {
                let from = dragged.index;
                page.changed(|draft| move_route(draft, from, index), cx)
            }))
            .child(line)
            .child(grip)
            .into_any_element()
    }

    /// A route's model, picked from its account's models of the pool's model.
    fn model_picker(
        &self,
        editor: &Editor,
        index: usize,
        member: &PoolMember,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = editor.open == Some(Open::Model(index));
        let current = route_model(&editor.draft, member);
        let catalog = self.catalog_of(member).map(|at| (at, &self.catalogs[at].0));
        let shown = current.map_or_else(
            || "Choose a model".to_owned(),
            |target| {
                catalog
                    .and_then(|(_, catalog)| {
                        catalog
                            .models
                            .iter()
                            .find(|model| model.id == target.model_id)
                    })
                    .map_or_else(|| target.model_id.clone(), |model| model.label.clone())
            },
        );
        let pill = theme.text.opacity(0.045);
        let hover = theme.text.opacity(0.08);
        let trigger = crate::motion::feedback(
            div()
                .id(("pool-route-model", index))
                .flex_none()
                .max_w(px(220.))
                .h(px(ROW))
                .pl(px(10.))
                .pr(px(8.))
                .gap(px(6.))
                .rounded(px(7.))
                .flex()
                .flex_row()
                .items_center()
                .text_size(px(TEXT_BASE))
                .text_color(theme.text)
                .cursor_pointer(),
            if open { hover } else { pill },
            hover,
            hover,
            theme.motion,
        )
        .focus_border(theme.secondary)
        .on_click(
            cx.listener(move |page, _: &ClickEvent, _, cx| page.toggle(Open::Model(index), cx)),
        )
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .when(current.is_none(), |text| text.text_color(theme.muted))
                .child(shown),
        )
        .child(icons::icon(icons::KIT_CHEVRON, px(14.), theme.muted));
        let menu = open.then(|| {
            let offered = catalog.map_or_else(Vec::new, |(_, catalog)| {
                choices(
                    catalog,
                    pool_family(&self.catalogs, &editor.draft, Some(index)),
                )
            });
            let mut menu = crate::dropdown::surface(theme)
                .id(("pool-route-models", index))
                .min_w(px(220.))
                .max_h(px(280.))
                .overflow_y_scroll();
            if offered.is_empty() {
                menu = menu.child(
                    crate::dropdown::item(theme)
                        .text_color(theme.muted)
                        .child("This account reports no models"),
                );
            }
            if let Some((at, catalog)) = catalog {
                for model in offered {
                    let entry = &catalog.models[model];
                    let on = current.is_some_and(|target| target.model_id == entry.id);
                    menu = menu.child(
                        crate::dropdown::row(
                            SharedString::from(format!("pool-route-{index}-model-{model}")),
                            theme,
                        )
                        .child(crate::dropdown::label(entry.label.clone(), None, theme))
                        .when(on, |row| row.child(crate::dropdown::row_check(theme)))
                        .on_click(cx.listener(
                            move |page, _: &ClickEvent, _, cx| {
                                page.pick_model(index, at, model, cx)
                            },
                        )),
                    );
                }
            }
            menu.into_any_element()
        });
        crate::dropdown::floating(
            trigger,
            menu,
            crate::dropdown::Placement::Below { end: true },
            px(4.),
            cx.listener(move |page, _, _, cx| page.set_open(Open::Model(index), false, cx)),
        )
    }

    /// Add account, the card's last row: a menu of the accounts that can join.
    fn add_account(&self, editor: &Editor, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let trigger = add_row("pool-add-account", "Add account", theme)
            .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.toggle(Open::Add, cx)));
        let menu = (editor.open == Some(Open::Add)).then(|| {
            let addable = self.addable(&editor.draft);
            let mut menu = crate::dropdown::surface(theme)
                .id("pool-add-menu")
                .min_w(px(240.))
                .max_h(px(280.))
                .overflow_y_scroll();
            if addable.is_empty() {
                let words = if editor.draft.members.is_empty() {
                    "No connected accounts"
                } else {
                    "No other account has this model"
                };
                menu = menu.child(
                    crate::dropdown::item(theme)
                        .text_color(theme.muted)
                        .child(words),
                );
            }
            for (option, (catalog, model)) in addable.into_iter().enumerate() {
                let (account, label) = &self.catalogs[catalog];
                let name = if label.is_empty() {
                    account.account_id.clone()
                } else {
                    label.clone()
                };
                menu = menu.child(
                    crate::dropdown::row(("pool-add-option", option), theme)
                        .child(crate::dropdown::row_icon(icons::KIT_USER, theme))
                        .child(crate::dropdown::label(
                            name,
                            Some(provider_name(&account.provider_id).into()),
                            theme,
                        ))
                        .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                            page.add(catalog, model, cx)
                        })),
                );
            }
            menu.into_any_element()
        });
        crate::dropdown::floating(
            trigger,
            menu,
            crate::dropdown::Placement::Below { end: false },
            px(4.),
            cx.listener(|page, _, _, cx| page.set_open(Open::Add, false, cx)),
        )
    }

    /// Routing: how it picks accounts, how many others a request may try, how many requests run
    /// at once, and when it spends a saved reset.
    fn routing(&self, editor: &Editor, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let draft = &editor.draft;
        let strategies: Vec<SharedString> = rules::ROUTING_STRATEGIES
            .iter()
            .map(|strategy| rules::routing_strategy_label(*strategy).into())
            .collect();
        let strategy = select_with_hint(
            "pool-strategy",
            260.,
            &strategies,
            rules::ROUTING_STRATEGIES
                .iter()
                .position(|strategy| *strategy == draft.strategy),
            editor.open == Some(Open::Strategy),
            false,
            "",
            None,
            SelectMenu::Control,
            theme,
            cx,
            |page: &mut Self, open, cx| page.set_open(Open::Strategy, open, cx),
            |page: &mut Self, index, cx| {
                if let Some(strategy) = rules::ROUTING_STRATEGIES.get(index).copied() {
                    page.changed(|draft| draft.strategy = strategy, cx);
                }
            },
        );
        let alternates: Vec<SharedString> = (0u8..=2)
            .map(|count| rules::alternates_label(count).into())
            .collect();
        let alternates = select_with_hint(
            "pool-alternates",
            260.,
            &alternates,
            Some(usize::from(draft.max_alternates.min(2))),
            editor.open == Some(Open::Alternates),
            false,
            "",
            None,
            SelectMenu::Control,
            theme,
            cx,
            |page: &mut Self, open, cx| page.set_open(Open::Alternates, open, cx),
            |page: &mut Self, index, cx| {
                let count = index.min(2) as u8;
                page.changed(|draft| draft.max_alternates = count, cx);
            },
        );
        let resets: Vec<SharedString> = RESETS
            .iter()
            .map(|policy| rules::reset_policy_label(*policy).into())
            .collect();
        let reset = select_with_hint(
            "pool-reset",
            260.,
            &resets,
            RESETS
                .iter()
                .position(|policy| *policy == draft.reset_policy),
            editor.open == Some(Open::Reset),
            false,
            "",
            None,
            SelectMenu::Control,
            theme,
            cx,
            |page: &mut Self, open, cx| page.set_open(Open::Reset, open, cx),
            |page: &mut Self, index, cx| {
                if let Some(policy) = RESETS.get(index).copied() {
                    page.changed(|draft| draft.reset_policy = policy, cx);
                }
            },
        );
        card(theme)
            .child(
                row(theme, false)
                    .child(row_icon(icons::KIT_LAYERS, theme))
                    .child(row_text("Pick accounts by", "", theme))
                    .child(strategy),
            )
            .child(
                row(theme, false)
                    .child(row_icon(icons::KIT_REPEAT, theme))
                    .child(row_text("Try other accounts", "", theme))
                    .child(alternates),
            )
            .child(
                row(theme, false)
                    .child(row_icon(icons::KIT_ACTIVITY, theme))
                    .child(row_text("Requests at once", "", theme))
                    .child(input_at(editor.concurrency.clone(), theme, 260.)),
            )
            .child(
                row(theme, true)
                    .child(row_icon(icons::KIT_REFRESH, theme))
                    .child(row_text("Use a saved reset", "", theme))
                    .child(reset),
            )
    }

    /// A new pool's bar: Cancel, then Add pool. Leaving with something in it asks first.
    fn create_bar(&self, editor: &Editor, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        if editor.confirming_discard {
            return div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(TEXT_BASE))
                        .text_color(theme.muted)
                        .child("Discard this pool?"),
                )
                .child(
                    outline_button("pool-keep-editing", "Keep editing", theme).on_click(
                        cx.listener(|page, _: &ClickEvent, _, cx| {
                            if let Some(editor) = &mut page.editor {
                                editor.confirming_discard = false;
                                page.trail
                                    .update(cx, |trail, _| trail.set_discard_destination(None));
                                cx.notify();
                            }
                        }),
                    ),
                )
                .child(
                    layout::danger_button("pool-discard", "Discard", theme)
                        .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.close(true, cx))),
                )
                .into_any_element();
        }
        div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().flex_1())
            .child(
                outline_button("pool-cancel", "Cancel", theme)
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.close(false, cx))),
            )
            .child(
                primary_button("pool-create", "Add pool", theme)
                    .when(editor.saving, |button| button.opacity(0.5))
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.create(cx))),
            )
            .into_any_element()
    }

    fn delete_dialog(
        &self,
        editor: &Editor,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = editor.draft.label.trim();
        let name = if name.is_empty() { "this pool" } else { name };
        let buttons = layout::footer()
            .child(
                layout::ghost_button("pool-delete-cancel", "Cancel", theme)
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.cancel_delete(cx))),
            )
            .child(
                layout::danger_button("pool-delete-confirm", "Delete", theme)
                    .when(editor.deleting, |button| {
                        button.cursor_default().opacity(0.5)
                    })
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.delete(cx))),
            );
        modal::render(
            &format!("Delete {name}?"),
            div()
                .text_size(px(TEXT_BASE))
                .text_color(theme.muted)
                .child("Chats using it pick another model."),
            buttons,
            theme,
            window,
            cx,
            Self::cancel_delete,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::providers::catalog::ModelProtocol;
    use kanto_contracts::providers::operations::ProviderOperation;

    fn model(id: &str) -> CatalogModelView {
        CatalogModelView {
            id: id.into(),
            label: id.into(),
            family: None,
            protocol: ModelProtocol::OpenAiResponses,
            speed_variants: vec![],
            supports_forced_tool_choice: false,
            operations: vec![ProviderOperation::Conversation],
            capabilities: Default::default(),
            selection_notice: None,
            cached_at: 0,
        }
    }

    fn account(id: &str, models: &[&str]) -> AccountCatalog {
        AccountCatalog {
            provider_id: "gateway".into(),
            account_id: id.into(),
            revision: 1,
            models: models.iter().map(|id| model(id)).collect(),
            usage: None,
        }
    }

    /// A model the inventory names as one of the Opus family.
    fn opus(id: &str) -> CatalogModelView {
        CatalogModelView {
            family: Some("claude-opus".into()),
            ..model(id)
        }
    }

    fn holding(id: &str, models: Vec<CatalogModelView>) -> AccountCatalog {
        AccountCatalog {
            models,
            ..account(id, &[])
        }
    }

    fn read(accounts: Vec<AccountCatalog>) -> Vec<(AccountCatalog, String)> {
        accounts
            .into_iter()
            .map(|catalog| (catalog, String::new()))
            .collect()
    }

    fn named(name: &str) -> PoolDraft {
        let mut draft = new_draft();
        rename(&mut draft, name);
        draft
    }

    fn order(draft: &PoolDraft) -> Vec<String> {
        let members = draft
            .members
            .iter()
            .map(|member| member.account_id.clone())
            .collect::<Vec<_>>();
        for alias in &draft.aliases {
            let targets = alias
                .targets
                .iter()
                .map(|target| target.account_id.clone())
                .collect::<Vec<_>>();
            assert_eq!(targets, members, "targets follow the routes");
        }
        members
    }

    #[test]
    fn a_pool_is_picked_by_its_name_in_lowercase_words() {
        assert_eq!(pool_slug("Opus 5.5"), "opus-5-5");
        assert_eq!(pool_slug("  --Team  Pool!! "), "team-pool");
        assert_eq!(pool_slug("Ünïcode"), "n-code");
        assert_eq!(pool_slug("!!!"), "");
        assert_eq!(pool_slug(&"a".repeat(90)).len(), 80);
        assert_eq!(pool_slug(&format!("{}-b", "a".repeat(79))), "a".repeat(79));
    }

    #[test]
    fn routes_add_move_and_go_with_their_targets_in_order() {
        let catalogs = read(vec![
            holding(
                "a",
                vec![opus("anthropic/opus"), model("anthropic/opus-fast")],
            ),
            holding("b", vec![opus("opus")]),
            holding("c", vec![opus("vendor/OPUS")]),
        ]);
        let mut draft = named("Opus");
        add_route(&mut draft, &catalogs[0].0, &opus("anthropic/opus"));
        add_route(&mut draft, &catalogs[1].0, &opus("opus"));
        add_route(&mut draft, &catalogs[2].0, &opus("vendor/OPUS"));
        assert_eq!(draft.aliases.len(), 1);
        assert_eq!(draft.aliases[0].slug, "opus");
        assert_eq!(draft.aliases[0].declared_identity, "anthropic/opus");
        assert!(draft.members.iter().all(|member| member.priority == 0));
        assert_eq!(order(&draft), ["a", "b", "c"]);
        // One family across the accounts, though no two ids match.
        assert_eq!(problem(&catalogs, &draft, &[]), None);
        // Before any catalog is read, only the same id counts as the same model.
        assert_eq!(
            problem(&[], &draft, &[]),
            Some("Every route must use the same model.")
        );

        move_route(&mut draft, 2, 0);
        assert_eq!(order(&draft), ["c", "a", "b"]);
        move_route(&mut draft, 0, 9);
        assert_eq!(order(&draft), ["c", "a", "b"]);

        set_model(&mut draft, 1, &model("anthropic/opus-fast"));
        assert_eq!(
            route_model(&draft, &draft.members[1]).unwrap().model_id,
            "anthropic/opus-fast"
        );
        assert_eq!(order(&draft), ["c", "a", "b"]);
        assert_eq!(
            problem(&catalogs, &draft, &[]),
            Some("Every route must use the same model.")
        );

        remove_route(&mut draft, 1);
        assert_eq!(order(&draft), ["c", "b"]);
        remove_route(&mut draft, 0);
        remove_route(&mut draft, 0);
        assert!(draft.members.is_empty());
        assert!(draft.aliases.is_empty());
        assert_eq!(problem(&catalogs, &draft, &[]), Some("Add a route."));
    }

    #[test]
    fn add_account_offers_accounts_with_the_pool_model() {
        let mut draft = named("Opus");
        let first = holding("a", vec![opus("anthropic/opus"), model("anthropic/haiku")]);
        assert_eq!(choices(&first, None), vec![0, 1]);
        add_route(&mut draft, &first, &first.models[0]);
        let catalogs = read(vec![first]);
        let family = pool_family(&catalogs, &draft, None);
        assert_eq!(family, Some("claude-opus"));
        let other = holding("b", vec![model("x/haiku"), opus("y/Opus")]);
        assert_eq!(choices(&other, family), vec![1]);
        // A model the inventory names no family for is never matched by its id's look.
        assert!(choices(&account("c", &["x/haiku", "z/opus"]), family).is_empty());
        // The route's own picker ignores itself, so a lone route can change model.
        assert_eq!(pool_family(&catalogs, &draft, Some(0)), None);
    }

    #[test]
    fn renaming_moves_the_name_chats_pick_until_it_was_set_apart() {
        let mut draft = named("Opus 5.5");
        add_route(&mut draft, &account("a", &["opus"]), &model("opus"));
        assert_eq!(draft.slug, "opus-5-5");
        rename(&mut draft, "Team Opus ");
        assert_eq!(draft.label, "Team Opus");
        assert_eq!(draft.slug, "team-opus");
        assert_eq!(draft.aliases[0].slug, "team-opus");
        assert_eq!(draft.aliases[0].label, "Team Opus");

        let mut kept = draft.clone();
        kept.slug = "custom".into();
        kept.aliases[0].slug = "custom".into();
        rename(&mut kept, "Other");
        assert_eq!(kept.slug, "custom");
        assert_eq!(kept.aliases[0].slug, "custom");
        assert_eq!(kept.aliases[0].label, "Other");
    }

    #[test]
    fn a_pool_that_cannot_save_says_why_in_the_mock_words() {
        let others = vec![PoolView {
            id: "other".into(),
            revision: 1,
            retired: false,
            default_provider: None,
            configuration: named("Taken"),
        }];
        assert_eq!(problem(&[], &named(" "), &others), Some("Enter a name."));
        assert_eq!(
            problem(&[], &named("!!"), &others),
            Some("Use letters or numbers in the name.")
        );
        assert_eq!(
            problem(&[], &named("taken"), &others),
            Some("Another pool already has this name.")
        );
        let mut draft = named("Opus");
        draft.members.push(PoolMember {
            provider_id: "gateway".into(),
            account_id: "a".into(),
            enabled: true,
            priority: 0,
            weight: 1,
        });
        assert_eq!(
            problem(&[], &draft, &others),
            Some("Choose a model from that account.")
        );
    }

    #[test]
    fn a_model_on_two_accounts_is_suggested_until_a_pool_uses_it() {
        let mut named_opus = opus("claude-opus-5-5");
        named_opus.label = "Claude Opus 5.5".into();
        let catalogs = read(vec![
            holding(
                "a",
                vec![named_opus, opus("claude-opus-4-1"), model("haiku")],
            ),
            holding("b", vec![opus("anthropic/claude-opus-5-5"), model("solo")]),
            holding("c", vec![model("haiku")]),
        ]);
        let offered = suggestions(&catalogs, &[]);
        let shown = offered
            .iter()
            .map(|draft| (draft.label.as_str(), draft.slug.as_str(), order(draft)))
            .collect::<Vec<_>>();
        assert_eq!(
            shown,
            [
                ("Opus 5.5", "opus-5-5", vec!["a".to_owned(), "b".to_owned()]),
                ("haiku", "haiku", vec!["a".to_owned(), "c".to_owned()]),
            ]
        );
        // One route per account: its first model of the family.
        assert_eq!(
            route_model(&offered[0], &offered[0].members[0])
                .unwrap()
                .model_id,
            "claude-opus-5-5"
        );
        assert_eq!(problem(&catalogs, &offered[0], &[]), None);

        let pool = PoolView {
            id: "pool".into(),
            revision: 1,
            retired: false,
            default_provider: None,
            configuration: offered[0].clone(),
        };
        let left = suggestions(&catalogs, std::slice::from_ref(&pool));
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].label, "haiku");
        let retired = PoolView {
            retired: true,
            ..pool
        };
        assert_eq!(suggestions(&catalogs, &[retired]).len(), 2);
    }

    #[test]
    fn requests_at_once_stay_between_one_and_256() {
        let mut draft = new_draft();
        assert_eq!(draft.max_alternates, 1);
        assert_eq!(draft.limits.concurrent_operations, 4);
        take_concurrency(&mut draft, "0");
        assert_eq!(draft.limits.concurrent_operations, 1);
        take_concurrency(&mut draft, " 900 ");
        assert_eq!(draft.limits.concurrent_operations, 256);
        take_concurrency(&mut draft, "lots");
        assert_eq!(draft.limits.concurrent_operations, 256);
    }

    #[test]
    fn a_change_made_while_saving_takes_the_daemon_ids() {
        let mut saved = named("Opus");
        add_route(&mut saved, &account("a", &["opus"]), &model("opus"));
        let mut draft = saved.clone();
        saved.aliases[0].id = Some("alias".into());
        saved.aliases[0].targets[0].id = Some("target-a".into());
        add_route(&mut draft, &account("b", &["opus"]), &model("opus"));
        take_ids(&mut draft, &saved);
        assert_eq!(draft.aliases[0].id.as_deref(), Some("alias"));
        assert_eq!(draft.aliases[0].targets[0].id.as_deref(), Some("target-a"));
        assert_eq!(draft.aliases[0].targets[1].id, None);
    }

    #[gpui::test]
    fn a_failed_read_keeps_the_pool_list(cx: &mut gpui::TestAppContext) {
        cx.new(|cx| {
            let trail = cx.new(|_| Trail::default());
            let mut page = PoolsPage::new(crate::settings::tests::session(), trail, cx);
            let saved = PoolView {
                id: "pool".into(),
                revision: 1,
                retired: false,
                default_provider: None,
                configuration: PoolDraft::default(),
            };
            let saved = PoolPage {
                pools: vec![saved],
                next_after: None,
            };
            page.finish_pool_read(None, Ok(saved.clone()), cx);
            page.finish_pool_read(None, Err(ClientError::Offline), cx);
            assert_eq!(page.pools, Some(saved));
            page
        });
    }

    #[gpui::test]
    fn a_failed_save_says_so_once_and_keeps_the_change(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            crate::toast::install(cx);
        });
        cx.new(|cx| {
            let trail = cx.new(|_| Trail::default());
            let mut page = PoolsPage::new(crate::settings::tests::session(), trail, cx);
            let mut saved = named("Opus");
            add_route(&mut saved, &account("a", &["opus"]), &model("opus"));
            page.open(
                Some(PoolView {
                    id: "pool".into(),
                    revision: 1,
                    retired: false,
                    default_provider: None,
                    configuration: saved,
                }),
                cx,
            );
            let editor = page.editor.as_mut().unwrap();
            editor.draft.max_alternates = 0;
            editor.saving = true;
            let sent = editor.draft.clone();
            page.finish_save("pool".into(), sent, Err(ClientError::Forbidden), cx);
            let editor = page.editor.as_ref().unwrap();
            assert!(!editor.saving);
            assert_eq!(editor.draft.max_alternates, 0);
            assert!(editor.saved.is_none());
            assert_eq!(crate::toast::shown(cx).as_deref(), Some(SAVE_ERROR));
            page
        });
    }
}
