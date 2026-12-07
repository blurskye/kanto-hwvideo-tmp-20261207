//! The actual list viewport owns edge scrolling, never the window or a sibling pane.
use super::*;
use dioxus::html::geometry::PixelsVector2D;

#[derive(Clone, Copy)]
pub(crate) struct Port(Signal<Option<Rc<MountedData>>>);

#[component]
pub(crate) fn DragScroll(
    #[props(extends = GlobalAttributes, extends = div)] attributes: Vec<Attribute>,
    children: Element,
    #[props(default)] onmounted: Option<EventHandler<MountedEvent>>,
    #[props(default)] onscroll: Option<EventHandler<ScrollEvent>>,
    #[props(default)] onresize: Option<EventHandler<ResizeEvent>>,
) -> Element {
    let mut node = use_signal(|| None);
    use_context_provider(|| Port(node));
    rsx! { Div { attributes: attributes,
        onmounted: move |event: MountedEvent| {
            node.set(Some(event.data()));
            if let Some(handler) = onmounted { handler.call(event); }
        },
        onscroll: move |event| if let Some(handler) = onscroll { handler.call(event); },
        onresize: move |event| if let Some(handler) = onresize { handler.call(event); },
        {children}
    } }
}

// Physical pointer coordinates, logical scroll offsets. No decorative smooth
// scrolling: the finger owns this motion even with reduced motion enabled.
fn velocity(x: f64, y: f64, view: Rect, scale: f64) -> f64 {
    if !view.valid()
        || !x.is_finite()
        || !y.is_finite()
        || !scale.is_finite()
        || scale <= 0.0
        || x < view.x
        || x > view.x + view.w
    {
        return 0.0;
    }
    // A captured finger commonly reaches the footer/header beyond this clipped
    // viewport. Keep scrolling at full speed there; only returning to the middle,
    // leaving this column, or ending the gesture stops it.
    let band = (56.0 * scale).min(view.h / 3.0);
    let top = ((view.y + band - y) / band).clamp(0.0, 1.0);
    let bottom = ((y - (view.y + view.h - band)) / band).clamp(0.0, 1.0);
    420.0 * (bottom * bottom - top * top)
}

pub(super) async fn drive(
    port: Port,
    mut gesture: Signal<Option<Gesture>>,
    nodes: Signal<BTreeMap<usize, Rc<MountedData>>>,
    ids: Signal<Vec<usize>>,
    ticket: crate::features::draft::Edit,
    cancel: Callback<()>,
    organizer: Organizer,
) {
    let cancel_current = {
        let ticket = ticket.clone();
        move || {
            if gesture
                .peek()
                .as_ref()
                .is_some_and(|g| g.ticket == ticket && !g.released)
            {
                cancel.call(());
            }
        }
    };
    let focus = crate::primitives::focus::current();
    let branch = try_consume_context::<crate::primitives::focus::Branch>();
    let Some(root) = port.0.peek().clone() else {
        return;
    };
    let Ok(offset) = root.get_scroll_offset().await else {
        return;
    };
    let mut top = offset.y;
    let mut previous = crate::platform::frame::now();
    loop {
        futures_timer::Delay::new(std::time::Duration::from_millis(16)).await;
        let Some(g) = gesture
            .peek()
            .clone()
            .filter(|g| g.ticket == ticket && !g.released)
        else {
            return;
        };
        if branch
            .as_ref()
            .is_some_and(|branch| !focus.branch_active(branch))
        {
            cancel_current();
            return;
        }
        #[cfg(target_arch = "wasm32")]
        if web_sys::window()
            .and_then(|w| w.document())
            .is_some_and(|d| d.hidden())
        {
            cancel_current();
            return;
        }
        let now = crate::platform::frame::now();
        let elapsed = ((now - previous) / 1000.0).clamp(0.0, 0.05);
        previous = now;
        if !g.active || !g.travelled || g.rects.is_empty() {
            continue;
        }
        let Ok((bounds, size, offset)) = futures_util::try_join!(
            root.get_client_rect(),
            root.get_scroll_size(),
            root.get_scroll_offset()
        ) else {
            cancel_current();
            return;
        };
        if !gesture
            .peek()
            .as_ref()
            .is_some_and(|g| g.ticket == ticket && !g.released)
        {
            return;
        }
        // Paging may append while held. Existing row identities/revision must
        // stay intact; never cancel merely because the next screenful arrived.
        let current_ids = ids.peek().clone();
        let mounted = nodes.peek().clone();
        let mut extra = Vec::new();
        if current_ids.starts_with(&g.ids) {
            for id in current_ids.iter().skip(g.ids.len()) {
                let Some(node) = mounted.get(id) else {
                    break;
                };
                let Ok(rect) = node.get_client_rect().await else {
                    break;
                };
                let rect = Rect {
                    x: rect.origin.x,
                    y: rect.origin.y,
                    w: rect.size.width,
                    h: rect.size.height,
                };
                if !rect.valid() {
                    break;
                }
                extra.push((*id, rect));
            }
        }
        let view = Rect {
            x: bounds.origin.x,
            y: bounds.origin.y,
            w: bounds.size.width,
            h: bounds.size.height,
        };
        let Some(g) = gesture
            .peek()
            .clone()
            .filter(|g| g.ticket == ticket && !g.released)
        else {
            return;
        };
        let speed = velocity(g.pointer_x, g.y, view, g.scale);
        let maximum = (size.height - view.h / g.scale).max(0.0);
        let target = (offset.y + speed * elapsed).clamp(0.0, maximum);
        let mut actual = offset.y;
        if (target - offset.y).abs() > 0.25 {
            if root
                .scroll(
                    PixelsVector2D::new(offset.x, target),
                    ScrollBehavior::Instant,
                )
                .await
                .is_err()
            {
                cancel_current();
                return;
            }
            let Ok(offset) = root.get_scroll_offset().await else {
                cancel_current();
                return;
            };
            actual = offset.y;
        }
        if (actual - top).abs() < 0.01 && extra.is_empty() {
            continue;
        }
        let mut targets = Vec::new();
        if (actual - top).abs() > 0.0 {
            let registered = organizer.targets.peek().clone();
            for (scope, (target, node)) in registered {
                if let Ok(rect) = node.get_client_rect().await {
                    let rect = Rect {
                        x: rect.origin.x,
                        y: rect.origin.y,
                        w: rect.size.width,
                        h: rect.size.height,
                    };
                    if rect.valid() {
                        targets.push((target, scope, rect));
                    }
                }
            }
        }
        if let Some(g) = gesture
            .write()
            .as_mut()
            .filter(|g| g.ticket == ticket && !g.released)
        {
            if (actual - top).abs() > 0.0 {
                g.targets = targets;
                g.over = None;
            }
            g.scrolled((actual - top) * g.scale);
            for (id, mut rect) in extra {
                if !g.ids.contains(&id) {
                    rect.y -= (actual - offset.y) * g.scale;
                    g.ids.push(id);
                    g.rects.push(rect);
                }
            }
            g.update(g.y);
            g.over = g
                .targets
                .iter()
                .find(|(_, _, r)| g.x >= r.x && g.x <= r.x + r.w && g.y >= r.y && g.y <= r.y + r.h)
                .map(|(target, scope, _)| (*target, *scope));
            organizer.point(g.over);
        } else {
            return;
        }
        top = actual;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edges_and_vertical_overshoot_scroll_until_the_finger_returns_or_leaves_the_column() {
        let view = Rect {
            x: 20.0,
            y: 100.0,
            w: 300.0,
            h: 400.0,
        };
        assert!(velocity(100.0, 110.0, view, 1.0) < -200.0);
        assert!(velocity(100.0, 490.0, view, 1.0) > 200.0);
        assert_eq!(velocity(100.0, 300.0, view, 1.0), 0.0);
        assert_eq!(velocity(0.0, 490.0, view, 1.0), 0.0);
        assert_eq!(velocity(100.0, 510.0, view, 1.0), 420.0);
        assert_eq!(velocity(100.0, 900.0, view, 1.0), 420.0);
        assert_eq!(velocity(100.0, 90.0, view, 1.0), -420.0);
        assert_eq!(velocity(100.0, 0.0, view, 1.0), -420.0);
        assert_eq!(velocity(100.0, f64::NAN, view, 1.0), 0.0);
    }
    #[test]
    fn scale_changes_the_physical_edge_band_not_logical_speed() {
        let a = Rect {
            x: 0.0,
            y: 0.0,
            w: 300.0,
            h: 400.0,
        };
        let b = Rect {
            x: 0.0,
            y: 0.0,
            w: 450.0,
            h: 600.0,
        };
        assert_eq!(
            velocity(100.0, 380.0, a, 1.0),
            velocity(150.0, 570.0, b, 1.5)
        );
    }
}
