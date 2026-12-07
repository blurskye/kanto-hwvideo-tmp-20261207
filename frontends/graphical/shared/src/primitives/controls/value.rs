//! Edits reach Rust asynchronously. Echoing a just-observed
//! value back into the editor can overwrite characters typed after that event.
//! Keep the DOM as owner of local edits; only external value changes are writes.
#[derive(Default)]
pub(super) struct Value {
    requested: Option<String>,
    sent: Option<String>,
    observed: Option<String>,
}
impl Value {
    pub fn observe(&mut self, value: String) {
        self.observed = Some(value);
    }

    /// The returned boolean forces deliberate external replacement even when it
    /// equals an older VDOM attribute (clear/restore/chat switch/normalization).
    pub fn render(&mut self, requested: &str) -> (String, bool) {
        let first = self.sent.is_none();
        let changed = self.requested.as_deref() != Some(requested);
        let local_echo = self.observed.as_deref() == Some(requested);
        let write = first || (changed && !local_echo);
        if write {
            self.sent = Some(requested.to_owned());
            self.observed = None;
        }
        self.requested = Some(requested.to_owned());
        (self.sent.clone().unwrap_or_default(), write)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn current_render_controls_volatile_writes_in_the_real_vdom() {
        use dioxus::prelude::*;
        fn app() -> Element {
            let volatile = dioxus::core::generation() % 2 == 0;
            let attributes = vec![Attribute::new("value", "", None, volatile)];
            rsx! { textarea { ..attributes } }
        }
        let mut dom = VirtualDom::new(app);
        dom.rebuild_in_place();
        for expected in [0, 1, 0, 1] {
            dom.mark_dirty(ScopeId::APP);
            let edits = dom.render_immediate_to_vec();
            let writes = edits
                .edits
                .iter()
                .filter(|edit| {
                    matches!(
                        edit,
                        dioxus::core::Mutation::SetAttribute { name: "value", .. }
                    )
                })
                .count();
            assert_eq!(
                writes, expected,
                "Only the current render can request a value replacement"
            );
        }
    }
    #[test]
    fn native_keystrokes_do_not_emit_stale_value_writes() {
        let mut state = Value::default();
        assert_eq!(state.render(""), ("".into(), true));
        for value in ["N", "Na", "Native", "Native α", "Native α\n0123456789"] {
            state.observe(value.into());
            assert_eq!(state.render(value), ("".into(), false));
            assert_eq!(state.render(value), ("".into(), false));
        }
        assert_eq!(
            state.render(""),
            ("".into(), true),
            "external clear must reach the real DOM"
        );
        assert_eq!(state.render(""), ("".into(), false));
        assert_eq!(
            state.render("Native α\n0123456789"),
            ("Native α\n0123456789".into(), true),
            "restoring the last observed draft is still external"
        );
    }
    #[test]
    fn normalization_and_return_to_initial_value_are_real_writes() {
        let mut state = Value::default();
        state.render("initial");
        state.observe("initial plus".into());
        assert_eq!(state.render("initial plus"), ("initial".into(), false));
        assert_eq!(state.render("initial"), ("initial".into(), true));
        state.observe("new ".into());
        assert_eq!(state.render("NEW"), ("NEW".into(), true));
        assert_eq!(state.render("NEW"), ("NEW".into(), false));
        state.observe("".into());
        assert_eq!(
            state.render(""),
            ("NEW".into(), false),
            "local select-all/delete already edited the DOM"
        );
    }
}
