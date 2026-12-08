use super::*;
use crate::tui::widgets;
use ratatui::{
    layout::{Margin, Rect},
    widgets::Clear,
    Frame,
};

pub(in crate::tui) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    owner: &SettingsOwner,
    access: kanto_contracts::runs::access::AccessScope,
    no_color: bool,
) {
    if owner.hub.visible {
        super::hub::render::draw(frame, area, owner, access, no_color);
        return;
    }
    if owner.skills.visible || owner.mcp.visible || owner.memory.visible || owner.context.visible {
        let rect = area.inner(Margin {
            horizontal: 1,
            vertical: 1,
        });
        frame.render_widget(Clear, rect);
        frame.render_widget(
            widgets::pane(rect.width, "Settings", None, false, no_color),
            rect,
        );
        let inner = rect.inner(Margin {
            horizontal: 2,
            vertical: 1,
        });
        let footer = Rect::new(inner.x, inner.bottom().saturating_sub(1), inner.width, 1);
        let body = Rect {
            height: inner.height.saturating_sub(1),
            ..inner
        };
        if owner.skills.visible {
            skills::draw(frame, body, footer, &owner.skills, no_color);
        } else if owner.mcp.visible {
            mcp::draw(frame, body, footer, &owner.mcp, no_color);
        } else if owner.memory.visible {
            memory::draw(frame, body, footer, &owner.memory, no_color);
        } else {
            context::draw(frame, body, footer, &owner.context, no_color);
        }
        return;
    }
}
