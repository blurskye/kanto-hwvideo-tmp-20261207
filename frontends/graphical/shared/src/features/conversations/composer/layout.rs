//! Measured composer room in logical pixels, shared by toolbar and runtime menu.
use dioxus::prelude::*;

#[derive(Clone, Copy)]
pub(crate) struct ComposerLayout {
    pub surface: Signal<Option<MountedEvent>>,
    pub revision: Signal<u64>,
    measurements: Signal<Measurements>,
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Measurements {
    available: Option<f64>,
    slots: [Option<f64>; 5],
    /// The runtime pill without the agent name, and that with the model name
    /// cut to about six letters.
    runtime_short: Option<(f64, f64)>,
    /// Each pill label with its gap, kept from when it last showed, and
    /// whether it shows now (the Access slot is narrower while they hide).
    labels: [(f64, bool); 2],
}

/// How far a tight toolbar gives way, as the mock's composer: the agent name
/// goes first (the model name may then shrink to about six letters), then the
/// project and access labels. Nothing ever moves under Send.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Squeeze {
    /// 0 fits; 1 hides the agent name; 2 also hides the project and access
    /// names (a folder and a shield stand in for them).
    pub level: u8,
    /// The runtime pill's width while the agent name hides.
    pub runtime: Option<f64>,
}

#[derive(Clone, Copy)]
pub(crate) enum Slot {
    Files,
    /// The whole project | access pill.
    Access,
    Runtime,
    Context,
    Send,
}

/// A label in the project | access pill.
#[derive(Clone, Copy)]
pub(crate) enum Label {
    Access,
    Project,
}

pub(crate) fn provide() -> ComposerLayout {
    let layout = ComposerLayout {
        surface: use_signal(|| None),
        revision: use_signal(|| 0),
        measurements: use_signal(Measurements::default),
    };
    use_context_provider(|| layout);
    layout
}

impl ComposerLayout {
    // ResizeObserver border-box sizes are already layout/CSS pixels.
    // Only get_client_rect needs zoom normalization.
    pub fn measure(mut self, slot: Option<Slot>, width: f64) {
        if !width.is_finite() || width <= 0.0 {
            return;
        }
        let mut next = *self.measurements.peek();
        match slot {
            Some(slot) => next.slots[slot as usize] = Some(width),
            None => next.available = Some(width),
        }
        if next != *self.measurements.peek() {
            self.measurements.set(next);
            self.revision += 1;
        }
    }

    pub fn measure_runtime_short(mut self, short: f64, min: f64) {
        let mut next = *self.measurements.peek();
        next.runtime_short = Some((short, min.min(short)));
        if next != *self.measurements.peek() {
            self.measurements.set(next);
            self.revision += 1;
        }
    }

    /// A pill label's border box; 0 while the squeezed toolbar hides it.
    pub fn measure_label(mut self, label: Label, width: f64) {
        if !width.is_finite() || width < 0.0 {
            return;
        }
        let mut next = *self.measurements.peek();
        let (kept, shown) = &mut next.labels[label as usize];
        *shown = width > 0.0;
        if width > 0.0 {
            // The trigger's 5px gap before the label goes with it.
            *kept = width + 5.0;
        }
        if next != *self.measurements.peek() {
            self.measurements.set(next);
            self.revision += 1;
        }
    }

    /// A slot that left the toolbar (the context ring hides while its value is
    /// unknown) no longer takes room.
    pub fn forget(mut self, slot: Slot) {
        let mut next = *self.measurements.peek();
        if next.slots[slot as usize].take().is_some() {
            self.measurements.set(next);
            self.revision += 1;
        }
    }

    pub fn width(self) -> f64 {
        self.measurements.read().available.unwrap_or(840.0)
    }

    pub fn squeeze(self) -> Squeeze {
        let measured = self.measurements.read();
        let (Some((available, fixed, access)), Some(runtime)) =
            (parts(&measured), measured.slots[Slot::Runtime as usize])
        else {
            return Squeeze::default();
        };
        let (short, min) = measured.runtime_short.unwrap_or((runtime, runtime));
        give_way(available, fixed, access, [runtime, short, min])
    }

    /// The most the runtime pill may take: the room the rest of the toolbar
    /// leaves, so the open pill (its provider slides in) ellipsizes the model.
    pub fn runtime_room(self) -> Option<f64> {
        let measured = self.measurements.read();
        let (available, fixed, access) = parts(&measured)?;
        Some((available - fixed - access).floor().max(0.0))
    }
}

impl Squeeze {
    /// The toolbar's runtime widths: the squeezed pill and the room it may take.
    pub fn style(self, room: Option<f64>) -> String {
        let short = self
            .runtime
            .map(|width| format!("--runtime-short:{width}px;"))
            .unwrap_or_default();
        let room = room
            .map(|width| format!("--runtime-max:{width}px;"))
            .unwrap_or_default();
        short + &room
    }
}

/// The toolbar's width, what +, the context ring, send and the gaps take, and
/// the project | access pill with its names showing.
fn parts(measured: &Measurements) -> Option<(f64, f64, f64)> {
    let available = measured.available?;
    let [Some(files), Some(access), _, context, Some(send)] = measured.slots else {
        return None;
    };
    let fixed = files + context.unwrap_or(0.0) + send + 4.0 * 4.0;
    Some((available, fixed, full_pill(access, measured.labels)))
}

/// A squeezed pill's 14px icon and its 5px gap, standing in for a name.
const ICON: f64 = 19.0;

/// The project | access pill with both names showing: what it measures now,
/// plus each hidden name as it last showed, less the icon standing in for it.
fn full_pill(measured: f64, labels: [(f64, bool); 2]) -> f64 {
    labels.iter().fold(measured, |pill, &(label, shown)| {
        if shown || label <= 0.0 {
            pill
        } else {
            pill + label - ICON
        }
    })
}

pub(crate) fn logical_length(physical: f64, scale: f64) -> Option<f64> {
    let logical = physical / scale;
    (scale.is_finite() && scale > 0.0 && logical.is_finite() && logical > 0.0).then_some(logical)
}

/// `fixed` is plus, context, send and the gaps; `runtime` is the pill in
/// full, without the agent, and that with the model name cut short.
fn give_way(available: f64, fixed: f64, access: f64, runtime: [f64; 3]) -> Squeeze {
    let [full, short, min] = runtime;
    let fits = |runtime: f64| available >= fixed + access + runtime;
    if fits(full) {
        Squeeze::default()
    } else if fits(min) {
        Squeeze {
            level: 1,
            runtime: Some((available - fixed - access).min(short).ceil()),
        }
    } else {
        Squeeze {
            level: 2,
            runtime: Some(short.ceil()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Bounds {
    pub left: f64,
    pub right: f64,
    pub top: f64,
    pub bottom: f64,
}

/// Where a runtime panel fits: its width and height limits, how far its right
/// edge moves in from the pill's, and (a settings row) whether it opens below.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct MenuPlacement {
    pub room: f64,
    pub inset: f64,
    pub height: f64,
    pub down: bool,
}

/// The composer's panel opens above the pill, inside the chat (not the window).
pub(crate) fn runtime_placement(anchor: Bounds, bounds: Bounds) -> MenuPlacement {
    let right = anchor.right.min(bounds.right - 16.0);
    MenuPlacement {
        room: (right - bounds.left - 16.0).max(0.0),
        inset: (anchor.right - right).max(0.0),
        height: (anchor.top - bounds.top - 16.0 - 6.0).clamp(0.0, 480.0),
        down: false,
    }
}

/// The project | access panel opens above the pill from its left edge.
pub(crate) fn place_placement(anchor: Bounds, window: (f64, f64)) -> MenuPlacement {
    MenuPlacement {
        room: (window.0 - anchor.left - 12.0).max(0.0),
        inset: 0.0,
        height: (anchor.top - 16.0 - 6.0).clamp(0.0, 392.0),
        down: false,
    }
}

/// A settings row's panel opens below unless it only fits above.
pub(crate) fn field_placement(anchor: Bounds, window: (f64, f64)) -> MenuPlacement {
    let below = window.1 - anchor.bottom - 18.0;
    let above = anchor.top - 18.0;
    let up = below < 300.0 && above > below;
    let right = anchor.right.min(window.0 - 12.0);
    MenuPlacement {
        room: (right - 12.0).max(0.0),
        inset: (anchor.right - right).max(0.0),
        height: (if up { above } else { below }).clamp(0.0, 480.0),
        down: !up,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toolbar_gives_way_in_the_mock_order_and_never_wraps() {
        // Plus, send and gaps take 88px; access 120px; the pill 236px in full,
        // 150px without the agent, 120px with the model name cut short.
        let pill = [236.0, 150.0, 120.0];
        assert_eq!(give_way(444.0, 88.0, 120.0, pill), Squeeze::default());
        assert_eq!(
            give_way(443.0, 88.0, 120.0, pill),
            Squeeze {
                level: 1,
                runtime: Some(150.0)
            }
        );
        // The model name gives way before the access label does.
        assert_eq!(
            give_way(338.0, 88.0, 120.0, pill),
            Squeeze {
                level: 1,
                runtime: Some(130.0)
            }
        );
        assert_eq!(
            give_way(327.0, 88.0, 120.0, pill),
            Squeeze {
                level: 2,
                runtime: Some(150.0)
            }
        );
        for scale in [0.8, 0.9, 1.0, 1.1, 1.25, 1.5] {
            assert_eq!(logical_length(468.0 * scale, scale), Some(468.0));
        }
        for (physical, scale) in [
            (0.0, 1.0),
            (20.0, 0.0),
            (f64::NAN, 1.0),
            (20.0, f64::INFINITY),
        ] {
            assert_eq!(logical_length(physical, scale), None);
        }
    }

    #[test]
    fn the_pill_counts_both_labels_while_they_hide() {
        // 280px in full: the access name 110px and the project name 80px,
        // gaps included. Hidden, each leaves its 19px icon.
        assert_eq!(full_pill(280.0, [(110.0, true), (80.0, true)]), 280.0);
        assert_eq!(full_pill(128.0, [(110.0, false), (80.0, false)]), 280.0);
        assert_eq!(full_pill(189.0, [(110.0, false), (80.0, true)]), 280.0);
        // A name not measured yet adds nothing.
        assert_eq!(full_pill(90.0, [(0.0, false); 2]), 90.0);
    }

    #[test]
    fn the_open_runtime_pill_takes_only_the_room_left() {
        let measured = Measurements {
            available: Some(600.0),
            slots: [Some(34.0), Some(200.0), Some(236.0), None, Some(34.0)],
            ..Default::default()
        };
        // + and send take 68px and the four gaps 16px.
        assert_eq!(parts(&measured), Some((600.0, 84.0, 200.0)));
        let squeezed = Squeeze {
            level: 1,
            runtime: Some(150.0),
        };
        assert_eq!(
            squeezed.style(Some(316.0)),
            "--runtime-short:150px;--runtime-max:316px;"
        );
        assert_eq!(Squeeze::default().style(None), "");
    }

    #[test]
    fn the_place_panel_grows_right_from_the_pill_and_up() {
        let anchor = Bounds {
            left: 360.0,
            right: 560.0,
            top: 500.0,
            bottom: 530.0,
        };
        assert_eq!(
            place_placement(anchor, (1280.0, 800.0)),
            MenuPlacement {
                room: 908.0,
                inset: 0.0,
                height: 392.0,
                down: false,
            }
        );
        let tight = place_placement(
            Bounds {
                top: 200.0,
                ..anchor
            },
            (700.0, 800.0),
        );
        assert_eq!((tight.room, tight.height), (328.0, 178.0));
    }

    #[test]
    fn panels_use_the_chat_bounds_not_the_window_width() {
        let anchor = Bounds {
            left: 530.0,
            right: 800.0,
            top: 500.0,
            bottom: 530.0,
        };
        let bounds = |left, right, top| Bounds {
            left,
            right,
            top,
            bottom: 800.0,
        };
        assert_eq!(
            runtime_placement(anchor, bounds(320.0, 900.0, 50.0)),
            MenuPlacement {
                room: 464.0,
                inset: 0.0,
                height: 428.0,
                down: false,
            }
        );
        let narrow = runtime_placement(anchor, bounds(520.0, 760.0, 440.0));
        assert_eq!(
            (narrow.room, narrow.inset, narrow.height),
            (208.0, 56.0, 38.0)
        );
        let none = runtime_placement(anchor, bounds(800.0, 820.0, 600.0));
        assert_eq!((none.room, none.height), (0.0, 0.0));
    }

    #[test]
    fn a_settings_row_opens_below_unless_only_above_fits() {
        let row = |top, right| Bounds {
            left: 600.0,
            right,
            top,
            bottom: top + 28.0,
        };
        let below = field_placement(row(200.0, 900.0), (1280.0, 800.0));
        assert!(below.down);
        assert_eq!((below.room, below.inset, below.height), (888.0, 0.0, 480.0));
        let above = field_placement(row(700.0, 900.0), (1280.0, 800.0));
        assert!(!above.down);
        assert_eq!(above.height, 480.0);
        let narrow = field_placement(row(200.0, 900.0), (880.0, 800.0));
        assert_eq!((narrow.room, narrow.inset), (856.0, 32.0));
    }
}
