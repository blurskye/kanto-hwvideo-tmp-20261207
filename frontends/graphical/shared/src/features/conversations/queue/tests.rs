use super::*;

fn item(n: u8, text: &str) -> Item {
    Item {
        reference: ComposerSubmissionReference {
            runtime_id: "a".repeat(32),
            nonce: format!("{n:032x}"),
        },
        text: text.into(),
        files: Vec::new(),
        speed: SpeedVariant::Default,
        directory: None,
        worktree: None,
    }
}

#[test]
fn queue_waits_for_exact_runs_and_admits_fifo_once() {
    let mut queue = Queue::default();
    let first = item(1, "first");
    let second = item(2, "second");
    queue.push(first.clone(), "current");
    queue.push(second.clone(), "current");
    queue.settle("unrelated", RunEnding::Completed);
    assert!(queue.next().is_none());
    queue.settle("current", RunEnding::Completed);
    assert_eq!(queue.next().unwrap().text, "first");
    assert!(queue.begin(&first.reference));
    assert!(!queue.begin(&second.reference));
    queue.admitted(
        &second.reference,
        "unrelated",
        ComposerStartup::BoundaryReturned,
    );
    assert_eq!(queue.items.len(), 2);
    queue.admitted(
        &first.reference,
        "first-run",
        ComposerStartup::BoundaryReturned,
    );
    assert!(queue.next().is_none());
    queue.settle("current", RunEnding::Completed);
    assert!(queue.next().is_none());
    queue.settle("first-run", RunEnding::Completed);
    assert_eq!(queue.next().unwrap().text, "second");
}

#[test]
fn a_ready_queue_cannot_send_the_item_being_edited() {
    let mut queue = Queue::default();
    let first = item(1, "old");
    queue.push(first.clone(), "current");
    queue.editing = Some((first.reference.clone(), "new".into()));

    queue.settle("current", RunEnding::Completed);

    assert!(queue.next().is_none());
    assert!(!queue.begin(&first.reference));
}

#[test]
fn queue_preserves_unsent_rows_on_stop_failure_and_unobserved_completion() {
    for ending in [Some(RunEnding::Cancelled), Some(RunEnding::Failed), None] {
        let mut queue = Queue::default();
        let first = item(1, "first");
        queue.push(first.clone(), "current");
        if let Some(ending) = ending {
            queue.settle("current", ending);
        } else {
            queue.pause_waiting();
        }
        assert!(queue.phase == Phase::Paused);
        assert!(queue.next().is_none());
        assert_eq!(queue.items.len(), 1);
        assert!(queue.begin(&first.reference));
        queue.rejected(&first.reference);
        assert!(queue.failed && queue.next().is_none());
        assert_eq!(queue.items[0].reference, first.reference);
    }
}
