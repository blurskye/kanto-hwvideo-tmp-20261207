//! Instant save for an item that already exists. A switch, picker or segment
//! saves at once; typing saves 600 ms after the last key and when the field is
//! left (blur, Enter, closing the page). A field that can't be saved as it is
//! (a blank name) keeps its saved value while the rest of the page still saves,
//! and the page shows that field's one line. A quiet "Saved" tick shows for a
//! moment after each save that went through, never after a refused one.
//!
//! Create flows ("New bot", "New secret") don't use this: they keep their
//! Create / Cancel bar.
use dioxus::{
    core::{current_scope_id, spawn_forever, Runtime},
    prelude::*,
};
use std::{collections::BTreeSet, future::Future, pin::Pin, time::Duration};

/// The pause after the last key before typed text saves.
pub(crate) const TYPING_MS: u64 = 600;
/// How long the "Saved" tick stays after a save.
pub(crate) const SAVED_MS: u64 = 1600;

/// The names of the fields a commit keeps at their saved value.
pub(crate) type BadFields = BTreeSet<&'static str>;

/// Fields the page can't save as they are, by name, each with the one line it
/// shows under that field.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct FieldProblems(Vec<(&'static str, String)>);

impl FieldProblems {
    /// Adds `message` for `field` when `bad`. The first message for a field wins.
    pub(crate) fn check(
        mut self,
        field: &'static str,
        bad: bool,
        message: impl Into<String>,
    ) -> Self {
        let message = message.into();
        if bad && !message.is_empty() && self.of(field).is_none() {
            self.0.push((field, message));
        }
        self
    }
    pub(crate) fn bad(&self) -> BadFields {
        self.0.iter().map(|(field, _)| *field).collect()
    }
    /// The first message to show.
    pub(crate) fn first(&self) -> Option<&str> {
        self.0.first().map(|(_, message)| message.as_str())
    }
    /// The message under one field.
    pub(crate) fn of(&self, field: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(name, _)| *name == field)
            .map(|(_, message)| message.as_str())
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// One save: resolves true when it went through, false when nothing was saved
/// (nothing changed, the item changed elsewhere, or the write failed).
pub(crate) type Commit = Pin<Box<dyn Future<Output = bool>>>;

/// A save that finished at once.
pub(crate) fn done(saved: bool) -> Commit {
    Box::pin(std::future::ready(saved))
}

/// A save that finishes later.
pub(crate) fn later(save: impl Future<Output = bool> + 'static) -> Commit {
    Box::pin(save)
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Autosave {
    owner: ScopeId,
    shown: Signal<bool>,
    /// Bumps on each key and each save; a pause only saves while it is the latest.
    typing: Signal<u64>,
    pending: Signal<bool>,
    fade: Signal<u64>,
    problems: Callback<(), FieldProblems>,
    commit: Callback<BadFields, Commit>,
}

/// Call it after the signals `commit` reads, so they outlive its last save.
pub(crate) fn use_autosave(
    problems: impl FnMut(()) -> FieldProblems + 'static,
    commit: impl FnMut(BadFields) -> Commit + 'static,
) -> Autosave {
    let problems = use_callback(problems);
    let commit = use_callback(commit);
    let auto = Autosave {
        owner: use_hook(current_scope_id),
        shown: use_signal(|| false),
        typing: use_signal(|| 0),
        pending: use_signal(|| false),
        fade: use_signal(|| 0),
        problems,
        commit,
    };
    // Leaving the page keeps what was typed.
    use_drop(move || {
        if auto.pending.try_peek().is_ok_and(|pending| *pending) {
            let skip = auto.problems.call(()).bad();
            let save = auto.commit.call(skip);
            spawn_forever(async move {
                let _ = save.await;
            });
        }
    });
    auto
}

impl Autosave {
    /// True for a moment after each save that went through.
    pub(crate) fn saved(&self) -> bool {
        (self.shown)()
    }
    /// The message under one field, while it can't be saved.
    pub(crate) fn problem(&self, field: &str) -> Option<String> {
        self.problems.call(()).of(field).map(str::to_owned)
    }
    /// A switch, picker or segment changed: save now, with any typed text.
    pub(crate) fn change(self) {
        self.save();
    }
    /// Free text changed: save after a pause.
    pub(crate) fn typed(mut self) {
        let turn = self.typing.peek().wrapping_add(1);
        self.typing.set(turn);
        self.pending.set(true);
        Runtime::current().spawn(self.owner, async move {
            futures_timer::Delay::new(Duration::from_millis(TYPING_MS)).await;
            if *self.typing.peek() == turn {
                self.save();
            }
        });
    }
    /// Save what was typed now (blur, Enter, closing the page).
    pub(crate) fn flush(self) {
        if *self.pending.peek() {
            self.save();
        }
    }
    fn save(mut self) {
        let turn = self.typing.peek().wrapping_add(1);
        self.typing.set(turn);
        self.pending.set(false);
        let skip = self.problems.call(()).bad();
        let save = self.commit.call(skip);
        Runtime::current().spawn(self.owner, async move {
            if save.await {
                self.show();
            }
        });
    }
    fn show(mut self) {
        let turn = self.fade.peek().wrapping_add(1);
        self.fade.set(turn);
        self.shown.set(true);
        Runtime::current().spawn(self.owner, async move {
            futures_timer::Delay::new(Duration::from_millis(SAVED_MS)).await;
            if *self.fade.peek() == turn {
                self.shown.set(false);
            }
        });
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::{cell::RefCell, time::Instant};

    thread_local! {
        static AUTO: RefCell<Option<(Autosave, Signal<String>, Signal<bool>)>> = const { RefCell::new(None) };
        static SAVES: RefCell<Vec<(String, bool, BadFields)>> = const { RefCell::new(Vec::new()) };
        static REFUSE: RefCell<bool> = const { RefCell::new(false) };
    }

    fn fixture() -> Element {
        let name = use_signal(|| "Kanto".to_owned());
        let on = use_signal(|| false);
        let auto = use_autosave(
            move |_| {
                FieldProblems::default().check(
                    "name",
                    name.peek().trim().is_empty(),
                    "Name can't be empty.",
                )
            },
            move |skip: BadFields| {
                let refused = REFUSE.with(|refuse| *refuse.borrow());
                SAVES.with(|saves| {
                    saves
                        .borrow_mut()
                        .push((name.peek().clone(), *on.peek(), skip.clone()))
                });
                done(!refused)
            },
        );
        AUTO.with(|slot| *slot.borrow_mut() = Some((auto, name, on)));
        rsx! { crate::features::settings::kit::SkSaved { on: auto.saved() } }
    }

    async fn run_for(dom: &mut VirtualDom, millis: u64) {
        let until = Instant::now() + Duration::from_millis(millis);
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            let _ = tokio::time::timeout(left, dom.wait_for_work()).await;
            dom.render_immediate_to_vec();
        }
    }

    fn act(dom: &VirtualDom, f: impl FnOnce(Autosave, Signal<String>, Signal<bool>)) {
        let (auto, name, on) = AUTO.with(|slot| slot.borrow().unwrap());
        dom.in_scope(ScopeId::APP, || f(auto, name, on));
    }

    fn saves() -> Vec<(String, bool, BadFields)> {
        SAVES.with(|saves| saves.borrow().clone())
    }

    #[tokio::test(flavor = "current_thread")]
    async fn typing_waits_for_a_pause_and_the_tick_follows_success_only() {
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        // A switch saves at once.
        act(&dom, |auto, _, mut on| {
            on.set(true);
            auto.change();
        });
        run_for(&mut dom, 50).await;
        assert_eq!(saves().len(), 1);
        assert!(dioxus::ssr::render(&dom).contains("sk-saved on"));
        // Keys inside the pause make one save, 600 ms after the last.
        for text in ["K", "Ka", "Kan"] {
            act(&dom, |auto, mut name, _| {
                name.set(text.to_owned());
                auto.typed();
            });
            run_for(&mut dom, 300).await;
        }
        assert_eq!(saves().len(), 1, "a key inside the pause must not save");
        run_for(&mut dom, 400).await;
        assert_eq!(saves().last().unwrap().0, "Kan");
        assert_eq!(saves().len(), 2);
        // The tick fades 1600 ms after the last save.
        run_for(&mut dom, SAVED_MS + 100).await;
        assert!(!dioxus::ssr::render(&dom).contains("sk-saved on"));
        // A blank name stays unsaved while the switch still saves.
        act(&dom, |auto, mut name, mut on| {
            name.set("  ".to_owned());
            auto.typed();
            on.set(false);
            auto.change();
        });
        run_for(&mut dom, 50).await;
        let (_, on, skip) = saves().last().unwrap().clone();
        assert!(!on);
        assert!(skip.contains("name"));
        act(&dom, |auto, _, _| {
            assert_eq!(
                auto.problem("name").as_deref(),
                Some("Name can't be empty.")
            )
        });
        // The typed pause was taken by that save: no second save follows.
        run_for(&mut dom, TYPING_MS + 100).await;
        assert_eq!(saves().len(), 3);
        // A refused save shows no tick.
        run_for(&mut dom, SAVED_MS).await;
        REFUSE.with(|refuse| *refuse.borrow_mut() = true);
        act(&dom, |auto, mut name, _| {
            name.set("Kanto".to_owned());
            auto.typed();
            auto.flush();
        });
        run_for(&mut dom, 50).await;
        assert_eq!(saves().len(), 4);
        assert!(!dioxus::ssr::render(&dom).contains("sk-saved on"));
    }
}
