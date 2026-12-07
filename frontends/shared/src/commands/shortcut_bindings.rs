//! Device overrides use stable action IDs; absent means default, [] means unassigned.
use super::shortcuts::{
    resolve_shortcut_with, shortcut_catalog, shortcut_spec, EffectiveBinding, ShortcutAction,
    ShortcutContext, ShortcutPlatform, NAVIGATION_SHORTCUTS,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MAX_BINDINGS: usize = 2;
pub const MAX_BINDINGS_BYTES: usize = 4096;

const NAMED_KEYS: &[&str] = &[
    "Enter",
    "Backspace",
    "Delete",
    "Insert",
    "Home",
    "End",
    "PageUp",
    "PageDown",
    "ArrowUp",
    "ArrowDown",
    "ArrowLeft",
    "ArrowRight",
];

/// Canonical spelling of a supported named key.
pub fn canonical_named_key(key: &str) -> Option<&'static str> {
    NAMED_KEYS
        .iter()
        .copied()
        .find(|name| name.eq_ignore_ascii_case(key))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chord {
    pub key: String,
    pub control: bool,
    pub meta: bool,
    pub alt: bool,
    pub shift: bool,
}
impl Chord {
    pub fn from_binding(binding: EffectiveBinding<'_>) -> Self {
        Self {
            key: binding.key.into(),
            control: binding.control,
            meta: binding.meta,
            alt: binding.alt,
            shift: binding.shift,
        }
    }
    pub fn effective(&self) -> EffectiveBinding<'_> {
        EffectiveBinding {
            key: &self.key,
            control: self.control,
            meta: self.meta,
            alt: self.alt,
            shift: self.shift,
        }
    }
    pub fn label(&self, platform: ShortcutPlatform) -> String {
        self.effective().label(platform)
    }
    fn validate(&self) -> Result<(), String> {
        let character = self.key.chars().count() == 1 && !self.key.chars().any(char::is_control);
        let function = self
            .key
            .strip_prefix('F')
            .and_then(|n| n.parse::<u8>().ok())
            .is_some_and(|n| (1..=24).contains(&n));
        let named = NAMED_KEYS.contains(&self.key.as_str());
        if self.key.len() > 32 || !(character || function || named) {
            return Err("Choose a letter, number, function key, or navigation key. Escape and Tab stay reserved.".into());
        }
        // Both send/newline choices belong to the mounted composer preference
        // owner, not a second shortcut override that can also consume Enter.
        if self.key.eq_ignore_ascii_case("Enter")
            && self.control
            && !(self.meta || self.alt || self.shift)
        {
            return Err("Ctrl+Enter is reserved for Send / newline in Chat & input.".into());
        }
        if !(self.control || self.meta || self.alt) {
            return Err("Include Ctrl, Alt, or Command so normal typing stays available.".into());
        }
        Ok(())
    }
}

pub fn available_while_typing(action: ShortcutAction) -> bool {
    shortcut_spec(action).allows_editable
        || matches!(
            action,
            ShortcutAction::CommandPalette
                | ShortcutAction::NewChat
                | ShortcutAction::FocusComposer
                | ShortcutAction::ToggleSidebar
                | ShortcutAction::OpenSettings
        )
}

pub fn editable(action: ShortcutAction) -> bool {
    !matches!(
        action,
        ShortcutAction::SurfaceClose | ShortcutAction::RunStop
    )
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Bindings(BTreeMap<String, Vec<Chord>>);
impl Bindings {
    pub fn chords(&self, action: ShortcutAction, platform: ShortcutPlatform) -> Vec<Chord> {
        self.0.get(action.id()).cloned().unwrap_or_else(|| {
            shortcut_spec(action)
                .app_bindings
                .iter()
                .map(|binding| Chord::from_binding(binding.effective(platform)))
                .collect()
        })
    }
    pub fn label(&self, action: ShortcutAction, platform: ShortcutPlatform) -> Option<String> {
        self.chords(action, platform)
            .first()
            .map(|chord| chord.label(platform))
    }
    pub fn parse(raw: &str, platform: ShortcutPlatform) -> Result<Self, String> {
        Self::parse_for_actions(raw, platform, |_| true)
    }

    /// Checks every override's shape, but checks conflicts only between dispatched actions.
    pub fn parse_for_actions(
        raw: &str,
        platform: ShortcutPlatform,
        dispatched: impl Fn(ShortcutAction) -> bool,
    ) -> Result<Self, String> {
        if raw.len() > MAX_BINDINGS_BYTES {
            return Err("Saved shortcuts exceed 4 KiB.".into());
        }
        let bindings: Self = serde_json::from_str(raw)
            .map_err(|_| "Saved shortcuts are not valid JSON.".to_owned())?;
        bindings.validate_for_actions(platform, dispatched)?;
        Ok(bindings)
    }
    pub fn validate(&self, platform: ShortcutPlatform) -> Result<(), String> {
        self.validate_for_actions(platform, |_| true)
    }

    fn validate_for_actions(
        &self,
        platform: ShortcutPlatform,
        dispatched: impl Fn(ShortcutAction) -> bool,
    ) -> Result<(), String> {
        for (id, chords) in &self.0 {
            let spec = shortcut_catalog()
                .find(|spec| spec.action.id() == id)
                .ok_or("Saved shortcuts contain an unknown action.")?;
            if !editable(spec.action) {
                return Err("Escape is built in for closing surfaces and stopping runs.".into());
            }
            if chords.len() > MAX_BINDINGS {
                return Err("Each action supports up to two shortcuts.".into());
            }
            for chord in chords {
                chord.validate()?;
            }
        }
        let mut seen: Vec<(Chord, &'static str, bool)> = Vec::new();
        // A newly added default must not invalidate an existing saved keymap.
        // An explicit edit to a navigation action still checks all available defaults.
        for spec in
            shortcut_catalog().filter(|spec| editable(spec.action) && dispatched(spec.action))
        {
            let is_new_default =
                NAVIGATION_SHORTCUTS.contains(spec) && !self.is_custom(spec.action);
            for chord in self.chords(spec.action, platform) {
                if let Some((_, title, _)) = seen.iter().find(|(other, _, was_default)| {
                    !is_new_default
                        && !was_default
                        && other.effective().matches(
                            &chord.key,
                            chord.control,
                            chord.meta,
                            chord.alt,
                            chord.shift,
                        )
                }) {
                    return Err(format!("{} is assigned to both {title} and {}. Change or remove the other shortcut first.", chord.label(platform), spec.title));
                }
                seen.push((chord, spec.title, is_new_default));
            }
        }
        Ok(())
    }
    pub fn changed(
        &self,
        action: ShortcutAction,
        index: Option<usize>,
        chord: Option<Chord>,
        platform: ShortcutPlatform,
    ) -> Result<Self, String> {
        if !editable(action) {
            return Err("This shortcut is built in.".into());
        }
        let mut chords = self.chords(action, platform);
        match (index, chord) {
            (Some(index), Some(chord)) if index < chords.len() => chords[index] = chord,
            (Some(index), None) if index < chords.len() => {
                chords.remove(index);
            }
            (None, Some(chord)) => chords.push(chord),
            _ => return Err("The shortcut changed. Reopen the editor.".into()),
        }
        self.with_chords(action, chords, platform)
    }

    /// Replaces one action's complete draft using the same rules as a single-chord edit.
    pub fn with_chords(
        &self,
        action: ShortcutAction,
        chords: Vec<Chord>,
        platform: ShortcutPlatform,
    ) -> Result<Self, String> {
        if !editable(action) {
            return Err("This shortcut is built in.".into());
        }
        // Leave retained legacy collisions to the same validation used when loading a map.
        let previous = self.chords(action, platform);
        let added = |chord: &Chord| {
            !previous.iter().any(|other| {
                other.effective().matches(
                    &chord.key,
                    chord.control,
                    chord.meta,
                    chord.alt,
                    chord.shift,
                )
            })
        };
        for spec in NAVIGATION_SHORTCUTS
            .iter()
            .filter(|spec| spec.action != action)
        {
            if let Some(conflict) = self.chords(spec.action, platform).iter().find(|other| {
                chords.iter().filter(|chord| added(chord)).any(|chord| {
                    other.effective().matches(
                        &chord.key,
                        chord.control,
                        chord.meta,
                        chord.alt,
                        chord.shift,
                    )
                })
            }) {
                return Err(format!(
                    "{} is already assigned to {}.",
                    conflict.label(platform),
                    spec.title
                ));
            }
        }
        let mut next = self.clone();
        next.0.insert(action.id().into(), chords);
        next.validate(platform)?;
        Ok(next)
    }
    pub fn is_custom(&self, action: ShortcutAction) -> bool {
        self.0.contains_key(action.id())
    }
    pub fn restored(
        &self,
        action: ShortcutAction,
        platform: ShortcutPlatform,
    ) -> Result<Self, String> {
        if !editable(action) {
            return Err("Escape remains built in.".into());
        }
        let mut next = self.clone();
        if next.0.remove(action.id()).is_none() {
            return Err("This action already uses its default shortcuts.".into());
        }
        next.validate(platform)?;
        Ok(next)
    }
    pub fn resolve(
        &self,
        platform: ShortcutPlatform,
        context: ShortcutContext,
        key: &str,
        control: bool,
        meta: bool,
        alt: bool,
        shift: bool,
    ) -> Option<ShortcutAction> {
        resolve_shortcut_with(
            ShortcutContext {
                editable: false,
                ..context
            },
            |spec| {
                if context.editable && !available_while_typing(spec.action) {
                    return false;
                }
                self.chords(spec.action, platform).iter().any(|chord| {
                    chord
                        .effective()
                        .matches(&key.to_lowercase(), control, meta, alt, shift)
                })
            },
        )
    }
}

/// A client keeps one resolver per keyboard owner and cancels on focus loss,
/// modal changes, key recording, and composition. Focus identity, not just an
/// editable flag, prevents a pending key from crossing panes.
#[derive(Debug, Default)]
pub struct ShortcutSequence(Option<u64>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolution {
    Pass,
    Consumed,
    LeaderPending,
    Action(ShortcutAction),
}

impl ShortcutSequence {
    pub fn cancel(&mut self) {
        self.0 = None;
    }

    pub fn resolve(
        &mut self,
        bindings: &Bindings,
        platform: ShortcutPlatform,
        context: ShortcutContext,
        focus: u64,
        event: EffectiveBinding<'_>,
        available: impl Fn(ShortcutAction) -> bool,
    ) -> Resolution {
        if context.surface_open || self.0.is_some_and(|pending| pending != focus) {
            self.cancel();
        }
        let matches = |action| {
            bindings.chords(action, platform).iter().any(|chord| {
                chord.effective().matches(
                    event.key,
                    event.control,
                    event.meta,
                    event.alt,
                    event.shift,
                )
            })
        };
        let prefix = !context.surface_open
            && available(ShortcutAction::Leader)
            && matches(ShortcutAction::Leader);
        if self.0.is_some() {
            if matches!(event.key, "Control" | "Meta" | "Alt" | "AltGraph" | "Shift") {
                return Resolution::LeaderPending;
            }
            self.cancel();
            if event.control || event.meta || event.alt || event.key == "Escape" {
                return Resolution::Consumed;
            }
            return shortcut_catalog()
                .map(|spec| spec.action)
                .find(|action| action.leader_key() == Some(event.key) && available(*action))
                .map_or(Resolution::Consumed, Resolution::Action);
        }
        if let Some(action) = bindings
            .resolve(
                platform,
                context,
                event.key,
                event.control,
                event.meta,
                event.alt,
                event.shift,
            )
            .filter(|action| available(*action))
        {
            return Resolution::Action(action);
        }
        if prefix {
            self.0 = Some(focus);
            return Resolution::LeaderPending;
        }
        if !context.surface_open {
            for spec in NAVIGATION_SHORTCUTS {
                if spec.action != ShortcutAction::Leader
                    && available(spec.action)
                    && matches(spec.action)
                {
                    return Resolution::Action(spec.action);
                }
            }
        }
        Resolution::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const PLATFORM: ShortcutPlatform = ShortcutPlatform::WindowsLinux;
    fn chord(key: &str) -> Chord {
        Chord {
            key: key.into(),
            control: true,
            meta: false,
            alt: true,
            shift: false,
        }
    }
    #[test]
    fn tab_family_saves_resolves_and_restores() {
        let defaults = Bindings::default();
        let map = defaults
            .changed(ShortcutAction::NextTab, None, Some(chord("j")), PLATFORM)
            .unwrap();
        assert!(map
            .changed(
                ShortcutAction::PreviousTab,
                None,
                Some(chord("j")),
                PLATFORM
            )
            .is_err());
        let map = Bindings::parse(&serde_json::to_string(&map).unwrap(), PLATFORM).unwrap();
        assert_eq!(
            ShortcutSequence::default().resolve(
                &map,
                PLATFORM,
                ShortcutContext::default(),
                1,
                chord("j").effective(),
                |_| true
            ),
            Resolution::Action(ShortcutAction::NextTab)
        );
        assert_eq!(
            map.restored(ShortcutAction::NextTab, PLATFORM).unwrap(),
            defaults
        );
    }

    #[test]
    fn leader_never_dispatches_its_prefix_or_crosses_focus() {
        let mut sequence = ShortcutSequence::default();
        let map = Bindings::default();
        let platform = ShortcutPlatform::MacOs;
        let prefix = map.chords(ShortcutAction::Leader, platform).remove(0);
        let mut key = |focus, event| {
            sequence.resolve(
                &map,
                platform,
                ShortcutContext::default(),
                focus,
                event,
                |_| true,
            )
        };
        let next = EffectiveBinding {
            key: "G",
            control: false,
            meta: false,
            alt: false,
            shift: true,
        };
        assert_eq!(key(1, prefix.effective()), Resolution::LeaderPending);
        assert_eq!(key(2, next), Resolution::Pass);
        assert_eq!(key(2, prefix.effective()), Resolution::LeaderPending);
        assert_eq!(
            key(
                2,
                EffectiveBinding {
                    control: true,
                    ..next
                }
            ),
            Resolution::Consumed
        );
        assert_eq!(key(2, next), Resolution::Pass);
        assert_eq!(key(2, prefix.effective()), Resolution::LeaderPending);
        assert_eq!(key(2, next), Resolution::Action(ShortcutAction::MainChat));
    }

    #[test]
    fn control_space_then_i_adds_a_project_without_stealing_plain_i() {
        let mut sequence = ShortcutSequence::default();
        let map = Bindings::default();
        let context = ShortcutContext::default();
        let prefix = map.chords(ShortcutAction::Leader, PLATFORM).remove(0);
        assert!(prefix.control);
        let i = EffectiveBinding {
            key: "i",
            control: false,
            meta: false,
            alt: false,
            shift: false,
        };
        let mut resolve = |key| sequence.resolve(&map, PLATFORM, context, 1, key, |_| true);
        assert_eq!(resolve(i), Resolution::Pass);
        assert_eq!(resolve(prefix.effective()), Resolution::LeaderPending);
        assert_eq!(resolve(i), Resolution::Action(ShortcutAction::AddProject));
    }

    #[test]
    fn palette_uses_the_desktop_command_shortcut() {
        let bindings = Bindings::default();
        assert_eq!(
            bindings
                .label(ShortcutAction::CommandPalette, PLATFORM)
                .as_deref(),
            Some("Ctrl+Shift+P")
        );
        assert_eq!(
            bindings.resolve(
                PLATFORM,
                ShortcutContext::default(),
                "p",
                true,
                false,
                false,
                true
            ),
            Some(ShortcutAction::CommandPalette)
        );
    }

    #[test]
    fn edit_add_remove_reload_and_reset_change_real_resolution() {
        let defaults = Bindings::default();
        let changed = defaults
            .changed(ShortcutAction::NewChat, Some(0), Some(chord("j")), PLATFORM)
            .unwrap();
        assert_eq!(
            changed.resolve(
                PLATFORM,
                ShortcutContext::default(),
                "j",
                true,
                false,
                true,
                false
            ),
            Some(ShortcutAction::NewChat)
        );
        assert_eq!(
            changed.resolve(
                PLATFORM,
                ShortcutContext::default(),
                "o",
                true,
                false,
                false,
                true
            ),
            None
        );
        let two = changed
            .changed(ShortcutAction::NewChat, None, Some(chord("h")), PLATFORM)
            .unwrap();
        assert_eq!(two.chords(ShortcutAction::NewChat, PLATFORM).len(), 2);
        assert!(two
            .changed(ShortcutAction::NewChat, None, Some(chord("g")), PLATFORM)
            .is_err());
        let one = two
            .changed(ShortcutAction::NewChat, Some(0), None, PLATFORM)
            .unwrap();
        let empty = one
            .changed(ShortcutAction::NewChat, Some(0), None, PLATFORM)
            .unwrap();
        assert_eq!(
            Bindings::parse(&serde_json::to_string(&empty).unwrap(), PLATFORM).unwrap(),
            empty
        );
        assert!(empty.chords(ShortcutAction::NewChat, PLATFORM).is_empty());
        assert_eq!(
            defaults.resolve(
                PLATFORM,
                ShortcutContext::default(),
                "o",
                true,
                false,
                false,
                true
            ),
            Some(ShortcutAction::NewChat)
        );
    }
    #[test]
    fn collisions_typing_and_escape_safety_cannot_be_overridden() {
        let map = Bindings::default();
        let conflict = map.chords(ShortcutAction::CommandPalette, PLATFORM)[0].clone();
        assert!(map
            .changed(ShortcutAction::NewChat, Some(0), Some(conflict), PLATFORM)
            .is_err());
        assert!(map
            .changed(ShortcutAction::SurfaceClose, Some(0), None, PLATFORM)
            .is_err());
        let bare = Chord {
            control: false,
            alt: false,
            ..chord("j")
        };
        assert!(map
            .changed(ShortcutAction::NewChat, Some(0), Some(bare), PLATFORM)
            .is_err());
        assert!(map
            .changed(
                ShortcutAction::NewChat,
                Some(0),
                Some(chord("Escape")),
                PLATFORM
            )
            .is_err());
        let send = Chord {
            key: "Enter".into(),
            alt: false,
            ..chord("j")
        };
        assert!(map
            .changed(ShortcutAction::NewChat, Some(0), Some(send), PLATFORM)
            .is_err());
        let map = map
            .changed(ShortcutAction::NewChat, Some(0), Some(chord("j")), PLATFORM)
            .unwrap();
        assert_eq!(
            map.resolve(
                PLATFORM,
                ShortcutContext {
                    editable: true,
                    ..Default::default()
                },
                "j",
                true,
                false,
                true,
                false
            ),
            Some(ShortcutAction::NewChat)
        );
        assert_eq!(
            map.resolve(
                PLATFORM,
                ShortcutContext {
                    editable: true,
                    ..Default::default()
                },
                "f",
                true,
                false,
                false,
                false
            ),
            None
        );
        for action in [
            ShortcutAction::CommandPalette,
            ShortcutAction::ToggleSidebar,
            ShortcutAction::OpenSettings,
            ShortcutAction::FocusComposer,
        ] {
            let chord = map.chords(action, PLATFORM)[0].clone();
            assert_eq!(
                map.resolve(
                    PLATFORM,
                    ShortcutContext {
                        editable: true,
                        ..Default::default()
                    },
                    &chord.key,
                    chord.control,
                    chord.meta,
                    chord.alt,
                    chord.shift
                ),
                Some(action)
            );
        }
        assert_eq!(
            map.resolve(
                PLATFORM,
                ShortcutContext {
                    editable: true,
                    surface_open: true,
                    run_active: true
                },
                "Escape",
                false,
                false,
                false,
                false
            ),
            Some(ShortcutAction::SurfaceClose)
        );
        assert_eq!(
            map.resolve(
                PLATFORM,
                ShortcutContext {
                    editable: true,
                    run_active: true,
                    ..Default::default()
                },
                "Escape",
                false,
                false,
                false,
                false
            ),
            Some(ShortcutAction::RunStop)
        );
        assert!(Bindings::parse(r#"{"unknown":[]}"#, PLATFORM).is_err());
        assert!(Bindings::parse(&" ".repeat(4097), PLATFORM).is_err());
    }
    #[test]
    fn default_labels_and_custom_meta_bindings_follow_platform() {
        assert_eq!(
            Bindings::default()
                .label(ShortcutAction::NewChat, ShortcutPlatform::MacOs)
                .as_deref(),
            Some("⇧⌘O")
        );
        let chord = Chord {
            control: false,
            meta: true,
            ..chord("j")
        };
        let map = Bindings::default()
            .changed(
                ShortcutAction::NewChat,
                Some(0),
                Some(chord),
                ShortcutPlatform::MacOs,
            )
            .unwrap();
        assert_eq!(
            map.label(ShortcutAction::NewChat, ShortcutPlatform::MacOs)
                .as_deref(),
            Some("⌥⌘J")
        );
    }
}
