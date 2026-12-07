//! Composer view of the same authorized chats used by Ctrl+X.
use crate::tui::{prompt::AgentPick, theme, TabId, TuiApp};
use kanto_contracts::runs::workers::WorkerTree;
use kanto_frontend_shared::presentation::subagent_bar::{bar_agents, bar_label, BarAgent};
use ratatui::{
    layout::Rect,
    style::Style,
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};
use unicode_width::UnicodeWidthStr;

pub(in crate::tui) struct Bar {
    agents: Vec<(BarAgent, &'static str)>,
    label: String,
    pub open: bool,
}

impl Bar {
    pub fn height(&self) -> u16 {
        1 + if self.open {
            1 + self.agents.len().min(9) as u16
        } else {
            0
        }
    }
}

impl TuiApp {
    pub(in crate::tui) fn composer_agents(&self) -> Option<(TabId, AgentPick, Bar)> {
        let chat = self.selected();
        let current = chat.chat_id();
        self.sessions.states().find_map(|owner| {
            let pane = owner.workbench.subagents.as_ref()?;
            if !pane.is_current(chat.session()) {
                return None;
            }
            let (main, children) = pane.chat_targets()?;
            if children.is_empty() || (current != main && !children.contains(&current)) {
                return None;
            }
            let root = pane.root_run_id.clone()?;
            let workers = pane
                .nodes
                .values()
                .filter_map(|node| node.worker.as_ref())
                .filter(|worker| children.contains(&worker.chat_id))
                .cloned()
                .collect::<Vec<_>>();
            let live = bar_agents(&WorkerTree {
                workers,
                ..Default::default()
            });
            let agent_for = |id: i64| {
                let agent = live
                    .iter()
                    .find(|agent| agent.chat_id == id && agent.live)
                    .or_else(|| live.iter().find(|agent| agent.chat_id == id));
                let (agent, node) = if let Some(agent) = agent {
                    (agent.clone(), pane.nodes.get(&agent.run_id)?)
                } else {
                    let node = pane.nodes.values().find(|node| {
                        node.worker
                            .as_ref()
                            .is_some_and(|worker| worker.chat_id == id && worker.depth > 0)
                    })?;
                    let worker = node.worker.as_ref()?;
                    (
                        BarAgent {
                            run_id: worker.run_id.clone(),
                            chat_id: id,
                            name: worker.name.clone(),
                            task: theme::task_line(&worker.assignment).into(),
                            live: worker.status.is_active(),
                        },
                        node,
                    )
                };
                Some((agent, node.status_label()))
            };
            let viewing = (current != main).then(|| agent_for(current)).flatten();
            if live.is_empty() && viewing.is_none() {
                return None;
            }
            let target_agents: Vec<_> = children
                .iter()
                .filter_map(|&id| {
                    agent_for(id).filter(|(agent, _)| {
                        live.iter().any(|x| x.chat_id == id) || viewing.is_some() || agent.live
                    })
                })
                .collect();
            let pick = AgentPick {
                tab: chat.id(),
                selection: chat.selection_generation(),
                root,
                main,
                children: target_agents
                    .iter()
                    .map(|(agent, _)| agent.chat_id)
                    .collect(),
            };
            let open = pane.composer_prefix.as_ref() == Some(&pick);
            let bar = Bar {
                label: bar_label(&live, viewing.as_ref().map(|(agent, _)| agent)),
                agents: target_agents,
                open,
            };
            Some((owner.id(), pick, bar))
        })
    }
}

/// The row's lead mark, as the mock's WorkMark: the spinner while it works,
/// then how it ended (done, failed, stopped).
fn mark(agent: &BarAgent, status: &str, spinner: &'static str, no_color: bool) -> Span<'static> {
    let (glyph, color) = if agent.live {
        (spinner, theme::ACCENT)
    } else {
        match status {
            "Didn't finish" => ("×", theme::RED),
            "Cancelled" | "Interrupted" => ("⊘", theme::MUTED),
            _ => ("✓", theme::MUTED),
        }
    };
    Span::styled(glyph, Style::default().fg(theme::color(no_color, color)))
}

/// `spinner` is the current spinner frame, shown while an agent works.
pub(in crate::tui) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    bar: &Bar,
    spinner: &'static str,
    no_color: bool,
) -> usize {
    use crate::tui::widgets::{fit_text, trailing_line};
    if area.is_empty() {
        return 0;
    }
    let quiet = theme::color(no_color, theme::MUTED);
    let muted = Style::default().fg(quiet);
    let base = theme::style(no_color, theme::TEXT, theme::BG);
    let width = usize::from(area.width);
    let paint = |frame: &mut Frame<'_>, y, left, right| {
        frame.render_widget(
            Paragraph::new(trailing_line(left, &right, width, 2, " ")).style(base),
            Rect::new(area.x, y, area.width, 1),
        );
    };
    let numbered = if bar.open {
        usize::from(area.height)
            .saturating_sub(2)
            .min(bar.agents.len())
            .min(9)
    } else {
        0
    };
    if bar.open && area.height > 1 {
        paint(
            frame,
            area.y,
            Line::styled("Main chat", base),
            Line::default(),
        );
        for (index, (agent, status)) in bar.agents.iter().take(numbered).enumerate() {
            let y = area.y + index as u16 + 1;
            let name = crate::render::display_text(&agent.name);
            let status_room = width.saturating_sub(6 + name.width().min(8));
            let right = if !agent.live && status_room >= 3 {
                Line::styled(fit_text(status, status_room), muted)
            } else {
                Line::default()
            };
            let left = Line::from(vec![
                Span::styled(format!("{} ", index + 1), base),
                mark(agent, status, spinner, no_color),
                Span::styled(format!(" {name}  "), base),
                Span::styled(crate::render::display_text(&agent.task), muted),
            ]);
            paint(frame, y, left, right);
        }
    }
    let mut left = Vec::new();
    if width >= 17 && bar.agents.iter().any(|(agent, _)| agent.live) {
        left.push(Span::styled(
            spinner,
            Style::default().fg(theme::color(no_color, theme::ACCENT)),
        ));
        left.push(Span::raw(" "));
    }
    left.push(Span::styled(
        fit_text(&crate::render::display_text(&bar.label), width),
        muted,
    ));
    paint(
        frame,
        area.bottom() - 1,
        Line::from(left),
        Line::styled(
            if bar.open {
                "↓ next ↑ main"
            } else {
                "Ctrl+X ↓"
            },
            muted,
        ),
    );
    numbered
}
