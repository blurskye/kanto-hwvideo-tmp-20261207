//! The Bots list's reorder, as the mock's flip: a row that changes place
//! slides from where it was to where it is over 200 ms, and one that moves up
//! rides over the rows it passes (lifted, with the sidebar's solid fill).
//! Every row is one height, so the distance is whole rows and nothing is
//! measured. The first list after loading, and reduced motion, hold still.
use dioxus::prelude::*;
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

const RISE_MS: u64 = 200;

/// One row's move: whole rows from its old place (positive when it came from
/// below), and which run it belongs to, so a new move restarts the animation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Move {
    rows: i64,
    run: u64,
}

impl Move {
    /// The classes a moving row adds after its own.
    pub(crate) fn class(&self) -> &'static str {
        match (self.rows > 0, self.run % 2 == 0) {
            (true, true) => " rise-a rising",
            (true, false) => " rise-b rising",
            (false, true) => " rise-a",
            (false, false) => " rise-b",
        }
    }

    pub(crate) fn style(&self) -> String {
        format!("--rise-rows:{}", self.rows)
    }
}

/// How far each row of `next` moved from its place in `last`, in rows.
fn moves(last: &[String], next: &[String]) -> Vec<(String, i64)> {
    next.iter()
        .enumerate()
        .filter_map(|(to, key)| {
            let from = last.iter().position(|old| old == key)?;
            (from != to).then(|| (key.clone(), from as i64 - to as i64))
        })
        .collect()
}

#[derive(Default)]
struct Memory {
    last: Vec<String>,
    shown: bool,
    moving: BTreeMap<String, Move>,
    run: u64,
}

/// The rows in motion for this order of keys.
pub(crate) fn use_rise(keys: Vec<String>) -> BTreeMap<String, Move> {
    let memory = use_hook(|| Rc::new(RefCell::new(Memory::default())));
    let tick = use_signal(|| 0_u64);
    let _ = tick();
    let mut state = memory.borrow_mut();
    if state.last != keys {
        if state.shown && !crate::features::appearance::motion_reduced() {
            state.run += 1;
            let run = state.run;
            for (key, rows) in moves(&state.last, &keys) {
                state.moving.insert(key, Move { rows, run });
            }
            let memory = memory.clone();
            spawn(async move {
                futures_timer::Delay::new(std::time::Duration::from_millis(RISE_MS)).await;
                memory.borrow_mut().moving.retain(|_, step| step.run != run);
                let mut tick = tick;
                tick += 1;
            });
        }
        state.shown = !keys.is_empty();
        state.last = keys;
    }
    state.moving.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_that_moves_up_counts_the_rows_it_passes() {
        let keys = |list: &[&str]| list.iter().map(|key| key.to_string()).collect::<Vec<_>>();
        let moved = moves(
            &keys(&["a", "b", "c", "d"]),
            &keys(&["c", "a", "b", "d", "e"]),
        );
        assert_eq!(
            moved,
            [
                ("c".to_string(), 2),
                ("a".to_string(), -1),
                ("b".to_string(), -1)
            ]
        );
        assert_eq!(Move { rows: 2, run: 1 }.class(), " rise-b rising");
        assert_eq!(Move { rows: -1, run: 2 }.class(), " rise-a");
    }
}
