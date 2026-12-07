use super::*;

fn state() -> State {
    let mut state = State::default();
    // Header and icon-row children mount after the body's direct inputs.
    for (id, chain, tab) in [
        (1, vec![1], false),
        (2, vec![1, 2], false),
        (3, vec![1, 2, 3], false),
        (4, vec![1, 2, 4], false),
        (5, vec![1, 2, 4, 5], false),
        (6, vec![1, 2, 4, 6], true),
        (7, vec![1, 2, 4, 7], true),
        (8, vec![1, 2, 3, 8], true),
        (9, vec![1, 2, 3, 9], true),
        (10, vec![1, 2, 4, 5, 10], true),
        (11, vec![1, 2, 4, 5, 11], true),
        (12, vec![1, 12], true),
    ] {
        state.nodes.insert(
            id,
            Node {
                element: None,
                chain,
                name: id.to_string(),
                label: String::new(),
                classes: String::new(),
                editable: false,
                autofocus: false,
                disabled: false,
                tab,
                current: false,
                region: None,
            },
        );
    }
    state
}

#[test]
fn tab_traverses_nested_branches_instead_of_mount_allocation_order() {
    let state = state();
    assert_eq!(state.tab_order(2), vec![8, 9, 10, 11, 6, 7]);
    let mut reverse = state.tab_order(2);
    reverse.reverse();
    assert_eq!(reverse, vec![7, 6, 11, 10, 9, 8]);
}

fn pane(name: &'static str, left: f64, top: f64, right: f64, bottom: f64) -> (&'static str, Area) {
    (
        name,
        Area {
            left,
            top,
            right,
            bottom,
        },
    )
}

/// The mock's panes.test.ts: sidebar, chat over composer, code with explorer
/// beside it, and a terminal under the code.
fn screen() -> Vec<(&'static str, Area)> {
    vec![
        pane("sidebar", 0., 50., 300., 900.),
        pane("chat", 301., 100., 800., 700.),
        pane("composer", 301., 701., 800., 900.),
        pane("code", 801., 100., 1200., 600.),
        pane("explorer", 1201., 100., 1500., 900.),
        pane("terminal", 801., 601., 1200., 900.),
    ]
}

fn go(from: &str, x: f64, y: f64, direction: Direction) -> Option<&'static str> {
    let all = screen();
    let start = all.iter().find(|(name, _)| *name == from).unwrap().1;
    let others: Vec<_> = all.into_iter().filter(|(name, _)| *name != from).collect();
    next_pane(&others, start, (x, y), direction)
}

#[test]
fn left_and_right_follow_the_row_the_cursor_is_on() {
    assert_eq!(go("code", 1000., 300., Direction::Left), Some("chat"));
    assert_eq!(
        go("terminal", 1000., 800., Direction::Left),
        Some("composer")
    );
    assert_eq!(go("chat", 500., 300., Direction::Right), Some("code"));
    assert_eq!(
        go("composer", 500., 800., Direction::Right),
        Some("terminal")
    );
    assert_eq!(go("code", 1000., 300., Direction::Right), Some("explorer"));
    assert_eq!(go("chat", 500., 300., Direction::Left), Some("sidebar"));
}

#[test]
fn up_and_down_follow_the_column_the_cursor_is_in() {
    assert_eq!(go("code", 1000., 300., Direction::Down), Some("terminal"));
    assert_eq!(go("terminal", 1000., 800., Direction::Up), Some("code"));
    assert_eq!(go("composer", 500., 800., Direction::Up), Some("chat"));
    assert_eq!(go("chat", 500., 300., Direction::Down), Some("composer"));
}

#[test]
fn at_the_edge_of_the_screen_nothing_happens() {
    assert_eq!(go("explorer", 1300., 300., Direction::Right), None);
    assert_eq!(go("sidebar", 100., 300., Direction::Left), None);
    assert_eq!(go("chat", 500., 300., Direction::Up), None);
    assert_eq!(go("composer", 500., 800., Direction::Down), None);
}

#[test]
fn a_cursor_between_panes_still_reaches_the_nearest_one() {
    let header = Area {
        left: 801.,
        top: 0.,
        right: 1200.,
        bottom: 90.,
    };
    let panes = [screen()[1], screen()[2]];
    assert_eq!(
        next_pane(&panes, header, (1000., 40.), Direction::Left),
        Some("chat")
    );
}

#[test]
fn tab_keeps_disabled_ancestor_and_modal_scope_guards() {
    let mut state = state();
    state.nodes.get_mut(&5).unwrap().disabled = true;
    state.nodes.get_mut(&9).unwrap().disabled = true;
    assert_eq!(state.tab_order(2), vec![8, 6, 7]);
    assert_eq!(state.tab_order(3), vec![8]);
    state.nodes.remove(&6);
    assert_eq!(state.tab_order(2), vec![8, 7]);
}
