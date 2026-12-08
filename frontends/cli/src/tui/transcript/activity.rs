//! One activity fold per turn. Individual tool/thought views still apply inside it.
use super::*;
use kanto_contracts::tools::ToolPresentationKind;
use kanto_frontend_shared::conversations::activity::{self, Step};

pub(super) struct ActivityFold {
    start: usize,
    end: usize,
    fold: activity::Fold,
}

impl ActivityFold {
    fn open(&self, t: &Transcript) -> bool {
        t.open_activity
            .get(&t.blocks[self.start].id)
            .copied()
            .unwrap_or(t.tool_calls == ToolCallView::Full)
    }

    pub(super) fn start(&self) -> usize {
        self.start
    }
    pub(super) fn end(&self) -> usize {
        self.end
    }

    pub(super) fn covers(&self, index: usize) -> bool {
        (self.start..self.end).contains(&index)
    }

    pub(super) fn visible(&self, t: &Transcript, block: &Block) -> bool {
        if self.open(t) {
            return true;
        }
        match block.kind {
            Kind::Reasoning => self.fold.live && block.streaming && t.reasoning_shown(block),
            Kind::Tool => {
                matches!(
                    block.fold,
                    Fold::Head { pinned: true, .. } | Fold::Member { pinned: true, .. }
                ) || block
                    .tool
                    .as_ref()
                    .is_some_and(|tool| pinned_tool(tool, self.fold.live))
            }
            _ => true,
        }
    }

    pub(super) fn live(&self) -> bool {
        self.fold.live
    }

    fn current_step(&self, t: &Transcript) -> String {
        t.blocks[self.start..self.end]
            .iter()
            .rev()
            .find_map(|block| {
                if block.kind == Kind::Reasoning && block.streaming {
                    return Some("Thinking".into());
                }
                let tool = block
                    .tool
                    .as_ref()
                    .filter(|tool| tool.state == ToolState::Running)?;
                let p = tool.presentation();
                if p.kind == ToolPresentationKind::Command
                    || p.bot_asks.iter().any(|ask| ask.answer.is_none())
                {
                    return None;
                }
                if p.kind == ToolPresentationKind::Delegate {
                    let name = block
                        .child_label
                        .as_ref()
                        .map(|(name, _)| name.as_str())
                        .or(p.target.as_deref())
                        .unwrap_or("agent");
                    return Some(format!(
                        "Waiting for {}",
                        name.split(" — ").next().unwrap_or(name)
                    ));
                }
                if tool.name == "exec" {
                    return None;
                }
                Some(match &p.target {
                    Some(target) if !target.is_empty() => format!("{} {target}", p.title),
                    _ => p.title.clone(),
                })
            })
            .unwrap_or_else(|| "Working".into())
    }

    fn target(&self, t: &Transcript) -> BlockId {
        // Separate from the first step's ID: Enter on the header toggles the
        // turn, while Enter on that first step still opens the tool or thought.
        BlockId(u64::MAX - t.blocks[self.start].id.0)
    }

    pub(super) fn row(&self, t: &Transcript, spinner: &str) -> SourceLine {
        let marker = if self.open(t) { "▾" } else { "▸" };
        let label = if self.fold.live {
            if let Some(retry) = &t.retry_activity {
                format!("↻ {retry}")
            } else {
                format!("{spinner} {}", self.current_step(t))
            }
        } else {
            activity::fold_summary(&self.fold)
        };
        let id = self.target(t);
        let color = if t.focused_activity == Some(id) {
            theme::ACCENT
        } else {
            MUTED
        };
        SourceLine {
            anchor: SourceAnchor {
                block: id.0,
                line: usize::MAX,
                byte: 0,
            },
            line: Line::styled(
                format!("{marker} {}", display_text(&label)),
                style(color, t.no_color),
            ),
            layout: SourceLayout::Plain,
        }
    }
}

pub(super) fn pinned_tool(tool: &ToolDisplay, live: bool) -> bool {
    let p = tool.presentation();
    p.kind == ToolPresentationKind::Delegate
        || !tool.presentation_known()
        || kanto_frontend_shared::tool_fold::visible(p)
        || tool::failed(tool)
        || tool.state == ToolState::Unknown
        || (!live && tool.state == ToolState::Running)
}

impl Transcript {
    pub(super) fn activity_folds(&self, running: bool) -> impl Iterator<Item = ActivityFold> + '_ {
        let mut start = 0;
        std::iter::from_fn(move || {
            while start < self.blocks.len() {
                let mut run = None;
                let mut end = start;
                while let Some(block) = self.blocks.get(end) {
                    if matches!(block.kind, Kind::User | Kind::Error) {
                        break;
                    }
                    if let Some(id) = block.run_id.as_deref() {
                        if run.is_some_and(|old| old != id) {
                            break;
                        }
                        run = Some(id);
                    }
                    end += 1;
                }
                let turn_start = start;
                let boundary = self
                    .blocks
                    .get(end)
                    .is_some_and(|block| matches!(block.kind, Kind::User | Kind::Error));
                start = end + boundary as usize;
                let live = running
                    && end == self.blocks.len()
                    && run.is_some_and(|id| {
                        self.run.as_ref().is_some_and(|ticket| ticket.run_id == id)
                    });
                let rows = self.blocks[turn_start..end].iter().map(|block| {
                    if let Some(tool) = &block.tool {
                        Step::Tool {
                            id: &tool.call_id,
                            script: tool.name == "exec",
                            calls: 1,
                            tool_ms: tool.duration_ms(),
                        }
                    } else if block.kind == Kind::Reasoning {
                        Step::Thinking(!block.source().trim().is_empty())
                    } else {
                        Step::Other
                    }
                });
                if let Some(fold) = activity::turn_fold(rows, live) {
                    if !fold.members.is_empty() {
                        return Some(ActivityFold {
                            start: turn_start + fold.members.start,
                            end: turn_start + fold.members.end,
                            fold,
                        });
                    }
                }
            }
            None
        })
    }

    pub(in crate::tui) fn toggle_activity(&mut self, id: BlockId, running: bool) -> bool {
        let Some(fold) = self
            .activity_folds(running)
            .find(|fold| fold.target(self) == id)
        else {
            return false;
        };
        let open = !fold.open(self);
        self.open_activity.insert(self.blocks[fold.start].id, open);
        self.focused_activity = Some(id);
        true
    }

    pub(in crate::tui) fn focus_activity(&mut self, id: Option<BlockId>) {
        self.focused_activity = id;
    }

    pub(in crate::tui) fn reading_targets(&self, running: bool) -> Vec<BlockId> {
        let mut folds = self.activity_folds(running).peekable();
        let mut targets = Vec::new();
        for (index, block) in self.blocks.iter().enumerate() {
            while folds.peek().is_some_and(|fold| fold.end <= index) {
                folds.next();
            }
            if let Some(fold) = folds.peek().filter(|fold| fold.covers(index)) {
                if fold.start == index {
                    targets.push(fold.target(self));
                }
                if !fold.visible(self, block) {
                    continue;
                }
            }
            if (block.kind == Kind::Tool && block.len > 0)
                || self.reasoning_target(block.id).is_some()
            {
                targets.push(block.id);
            }
        }
        targets
    }
}
