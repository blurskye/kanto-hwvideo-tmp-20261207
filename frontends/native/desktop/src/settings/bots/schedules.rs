//! A saved bot's Schedules on its Runs tab: its rows, "No schedules yet", and Add schedule, which
//! opens the new-schedule dialog running as the bot. A row opens the schedule on Scheduled.
use super::*;
use crate::settings::layout::empty;
use crate::settings::schedules::{
    editor::{EditorEvent, ScheduleEditor},
    schedule_row,
};
use kanto_client::schedules::SchedulesConnection;
use kanto_contracts::schedules::{PauseSchedule, ScheduleMutation, ScheduleView};

/// The most pages one read walks, as Scheduled does.
const MAX_PAGES: usize = 128;

/// This bot's live schedules, soonest first; those with no next run last.
pub(in crate::settings) fn of_bot(schedules: Vec<ScheduleView>, bot: &str) -> Vec<ScheduleView> {
    let mut own: Vec<ScheduleView> = schedules
        .into_iter()
        .filter(|schedule| {
            schedule.definition.bot_id.as_deref() == Some(bot)
                && !schedule.retired
                && schedule.definition.workflow.is_none()
        })
        .collect();
    own.sort_by_key(|schedule| schedule.next_at.unwrap_or(i64::MAX));
    own
}

impl BotsPage {
    /// The open bot's schedules, every page of them. Quiet on failure: the section then reads
    /// "No schedules yet" and Add schedule still works.
    pub(in crate::settings) fn load_schedules(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        let Some((id, _)) = editor.original.clone() else {
            return;
        };
        let connection = self.session.connection.clone();
        let bot = id.clone();
        editor._schedules = Some(crate::net::run_owned(
            cx,
            async move {
                let mut schedules = Vec::new();
                let mut after = None;
                for _ in 0..MAX_PAGES {
                    let page = connection.list_schedules(after).await?;
                    schedules.extend(page.schedules);
                    after = page.next_after;
                    if after.is_none() {
                        break;
                    }
                }
                Ok::<_, ClientError>(of_bot(schedules, &bot))
            },
            move |page: &mut Self, result, cx| {
                let Some(editor) = page.editor.as_mut().filter(|editor| {
                    editor
                        .original
                        .as_ref()
                        .is_some_and(|(open, _)| *open == id)
                }) else {
                    return;
                };
                editor._schedules = None;
                if let Ok(schedules) = result {
                    editor.schedules = schedules;
                }
                cx.notify();
            },
        ));
    }

    /// A row's switch: on or off at the revision the row shows, then the page's Saved tick.
    fn pause_schedule(&mut self, target: ScheduleMutation, paused: bool, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                let request = PauseSchedule { target, paused };
                connection
                    .pause_schedule(request)
                    .await
                    .map_err(|error| error.to_string())
            },
            |page, result, cx| {
                match result {
                    Ok(_) => {
                        if let Some(editor) = &mut page.editor {
                            editor.saved = Some(Self::saved_tick(cx));
                        }
                    }
                    Err(_) => crate::toast::show("Couldn't change the schedule.", cx),
                }
                page.load_schedules(cx);
            },
        );
    }

    /// Add schedule: the new-schedule dialog, running as this bot in its first project.
    fn add_schedule(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(editor) = &self.editor else {
            return;
        };
        let Some((id, _)) = &editor.original else {
            return;
        };
        let Some(bot) = self
            .bots
            .as_ref()
            .and_then(|bots| bots.iter().find(|bot| bot.id == *id))
            .cloned()
        else {
            return;
        };
        self.flush_bot(cx);
        let session = self.session.clone();
        let dialog = cx.new(|cx| ScheduleEditor::for_bot(session, &bot, cx));
        let events = cx.subscribe(&dialog, |page: &mut Self, _, event: &EditorEvent, cx| {
            match event {
                EditorEvent::Close => {
                    if let Some(editor) = &mut page.editor {
                        editor.schedule_dialog = None;
                    }
                }
                EditorEvent::Changed => page.load_schedules(cx),
                // A new schedule has no runs to start or chats to open yet.
                EditorEvent::Run(_) | EditorEvent::OpenChat(_) => {}
            }
            cx.notify();
        });
        if let Some(editor) = &mut self.editor {
            editor.schedule_dialog = Some((dialog, events));
        }
        cx.notify();
    }

    /// The new-schedule dialog, over the page while it is open.
    pub(super) fn schedule_dialog(&self) -> Option<AnyElement> {
        let (dialog, _) = self.editor.as_ref()?.schedule_dialog.as_ref()?;
        Some(dialog.clone().into_any_element())
    }

    /// Schedules: each of the bot's schedules, or "No schedules yet", then Add schedule.
    pub(super) fn schedules_section(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let editor = self.editor.as_ref().unwrap();
        let bot = editor.original.as_ref().and_then(|(id, _)| {
            self.bots
                .as_ref()
                .and_then(|bots| bots.iter().find(|bot| bot.id == *id))
        });
        let mut body = card(theme);
        if editor.schedules.is_empty() {
            body = body.child(empty("No schedules yet", theme).pl(px(40.)));
        }
        for schedule in &editor.schedules {
            let project = schedule
                .definition
                .project_directory_id
                .as_ref()
                .and_then(|id| self.project_names.get(id).cloned());
            let id = schedule.id.clone();
            body = body.child(schedule_row(
                schedule,
                bot,
                project,
                false,
                theme,
                cx,
                move |_: &mut Self, cx| cx.emit(super::super::OpenSchedule(id.clone())),
                |page: &mut Self, target, paused, cx| page.pause_schedule(target, paused, cx),
            ));
        }
        body = body.child(
            add_row("bot-add-schedule", "Add schedule", theme)
                .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.add_schedule(cx))),
        );
        compact_section("Schedules", div(), body, theme).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::of_bot;
    use kanto_contracts::schedules::ScheduleView;

    fn view(id: &str, bot: Option<&str>, next_at: Option<i64>, retired: bool) -> ScheduleView {
        let mut definition = crate::settings::schedules::editor::new_definition();
        definition.name = id.into();
        definition.bot_id = bot.map(str::to_owned);
        ScheduleView {
            id: id.into(),
            revision: 1,
            definition,
            retired,
            next_at,
            last: None,
            support_reason: None,
        }
    }

    #[test]
    fn a_bots_page_lists_only_its_live_schedules_soonest_first() {
        let listed = of_bot(
            vec![
                view("later", Some("scout"), Some(200), false),
                view("other", Some("forge"), Some(50), false),
                view("mine", None, Some(10), false),
                view("gone", Some("scout"), Some(20), true),
                view("off", Some("scout"), None, false),
                view("soon", Some("scout"), Some(100), false),
            ],
            "scout",
        );
        let ids: Vec<&str> = listed.iter().map(|schedule| schedule.id.as_str()).collect();
        assert_eq!(ids, ["soon", "later", "off"]);
    }
}
