//! Owned terminal lifecycle plus backend/input adapters shared with source tests.
use super::{render, TuiApp, TuiState};
use crossterm::cursor::SetCursorStyle;
use crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event, KeyEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::{Backend, CrosstermBackend};
use ratatui::Terminal;
use std::io;
use std::time::{Duration, Instant};

pub(super) const EDITOR_HANDOFF_UNCONFIRMED: &str =
    "Couldn't tell what the external editor did. Check the file.";

pub(super) fn run(state: TuiState) -> anyhow::Result<()> {
    run_owned(state, None, None)
}
pub(super) fn run_with_local_editor(
    state: TuiState,
    installed_local_runtime: String,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        !installed_local_runtime.is_empty()
            && installed_local_runtime == state.connection.context().runtime_id,
        "This editor is for a different machine."
    );
    run_owned(state, Some(installed_local_runtime), None)
}
pub(super) fn run_paired(state: TuiState, machine: String, label: String) -> anyhow::Result<()> {
    run_owned(state, None, Some((machine, label)))
}
fn run_owned(
    state: TuiState,
    installed_local_runtime: Option<String>,
    paired_machine: Option<(String, String)>,
) -> anyhow::Result<()> {
    use std::io::IsTerminal;
    anyhow::ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "The terminal app needs a terminal. Use kanto --run for scripts."
    );
    with_lifecycle(&mut NativeLifecycle, || {
        let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
        terminal.clear()?;
        let mut app = TuiApp::new(state);
        app.load_agents();
        app.installed_local_runtime = installed_local_runtime;
        // Only the pairing records on this computer; no machine is contacted.
        app.known_machines = kanto_client::machines_client::list_machines()
            .is_ok_and(|machines| !machines.is_empty());
        if let Some((machine, label)) = paired_machine {
            app.paired_machine = Some(machine);
            app.machine_label = label;
        }
        run_loop(&mut terminal, &mut app, &mut CrosstermInput)
    })
}

pub(crate) trait InputSource {
    fn next_event(&mut self, wait: Duration) -> anyhow::Result<Option<Event>>;
    fn copy_text(&mut self, _text: &str) -> anyhow::Result<bool> {
        Ok(false)
    }
    fn set_cursor_style(&mut self, _style: SetCursorStyle) -> anyhow::Result<()> {
        Ok(())
    }
}
struct CrosstermInput;
impl InputSource for CrosstermInput {
    fn set_cursor_style(&mut self, style: SetCursorStyle) -> anyhow::Result<()> {
        Ok(execute!(io::stdout(), style)?)
    }
    fn copy_text(&mut self, text: &str) -> anyhow::Result<bool> {
        use base64::Engine;
        use std::io::Write;
        // Only explicit input requests reach this adapter. Tool output can
        // never emit terminal controls; the entire payload is base64 encoded.
        let encoded = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
        let mut output = io::stdout().lock();
        write!(output, "\x1b]52;c;{encoded}\x07")?;
        output.flush()?;
        Ok(true)
    }
    fn next_event(&mut self, wait: Duration) -> anyhow::Result<Option<Event>> {
        if event::poll(wait)? {
            Ok(Some(event::read()?))
        } else {
            Ok(None)
        }
    }
}

pub(crate) fn run_loop<B: Backend, I: InputSource>(
    terminal: &mut Terminal<B>,
    app: &mut TuiApp,
    input: &mut I,
) -> anyhow::Result<()>
where
    B::Error: Send + Sync + 'static,
{
    let mut cursor_style = None;
    loop {
        app.drain_runtime_events()?;
        terminal.autoresize()?;
        let area = terminal.get_frame().area();
        app.poll(area)?;
        draw(terminal, app)?;
        let requested_style = app.cursor_style();
        if cursor_style != Some(requested_style) {
            input.set_cursor_style(requested_style)?;
            cursor_style = Some(requested_style);
        }
        if let Some(event) = input.next_event(Duration::from_millis(50))? {
            if dispatch(app, event)? {
                return Ok(());
            }
            if let Some(request) = app.external_editor_request.take() {
                if let Err(error) = app.perform_external_editor(request) {
                    log::debug!("{error:#} (opening the external editor)");
                    app.status(EDITOR_HANDOFF_UNCONFIRMED);
                }
                // Suspension resumed the SAME terminal modes. Invalidate its
                // screen/cursor cache even on error, then redraw retained state.
                terminal.clear()?;
                cursor_style = None;
            }
        }
        // Authorized paging can finish without another keypress.
        if app.clipboard_request.is_some() {
            copy_pending(app, input, Instant::now());
        }
    }
}

pub(super) struct ActionToast {
    pub tab: super::TabId,
    pub message: &'static str,
    pub tone: ratatui::style::Color,
    pub expires: Instant,
}

pub(crate) fn copy_pending(
    app: &mut TuiApp,
    input: &mut impl InputSource,
    now: Instant,
) -> Option<()> {
    let request = app.clipboard_request.take()?;
    if !app.clipboard_copy {
        return None;
    }
    let (message, tone) = match input.copy_text(&request.text) {
        Ok(true) => ("Copy request sent", super::theme::ACCENT),
        Ok(false) | Err(_) => ("Couldn't copy.", super::theme::RED),
    };
    action_toast(app, app.selected_id(), message, tone, now);
    Some(())
}

pub(super) fn action_toast(
    app: &mut TuiApp,
    tab: super::TabId,
    message: &'static str,
    tone: ratatui::style::Color,
    now: Instant,
) {
    app.toasts
        .retain(|toast| toast.expires > now && !(toast.tab == tab && toast.message == message));
    if app.toasts.len() >= 4 {
        app.toasts.pop_front();
    }
    app.toasts.push_back(ActionToast {
        tab,
        message,
        tone,
        expires: now + Duration::from_secs(4),
    });
}

pub(crate) fn draw<B: Backend>(terminal: &mut Terminal<B>, app: &mut TuiApp) -> anyhow::Result<()>
where
    B::Error: Send + Sync + 'static,
{
    let mut feedback = None;
    let mut painted_area = None;
    terminal.draw(|frame| {
        let area = frame.area();
        app.viewport = area;
        app.prepare_navigation_draw(area);
        painted_area = Some(area);
        feedback = Some(render(frame, app));
    })?;
    if let (Some(feedback), Some(area)) = (feedback, painted_area) {
        app.feedback(feedback);
        app.navigation_painted(area);
    }
    Ok(())
}

pub(crate) fn dispatch(app: &mut TuiApp, event: Event) -> anyhow::Result<bool> {
    let notice = match &event {
        Event::Paste(_) => Some("Couldn't paste the text."),
        Event::Key(_)
        | Event::Mouse(crossterm::event::MouseEvent {
            kind: crossterm::event::MouseEventKind::Down(_),
            ..
        }) => Some("Couldn't finish the action."),
        _ => None,
    };
    let result = match event {
        Event::Key(key) if key.kind != KeyEventKind::Release => app.handle_key(key),
        Event::Paste(text) => app.handle_paste(text).map(|_| false),
        event @ (Event::Mouse(_) | Event::Resize(_, _)) => app.handle_event(event),
        // Terminal::draw obtains actual backend size. Resizing never clears
        // prompt/revisions/Undo or the transcript's source anchor.
        _ => Ok(false),
    };
    match result {
        Ok(quit) => Ok(quit),
        Err(error) => {
            log::debug!("{error:#} (handling terminal input)");
            if let Some(notice) = notice {
                app.status(notice);
            }
            Ok(false)
        }
    }
}

trait Lifecycle {
    fn enable_raw(&mut self) -> anyhow::Result<()>;
    fn enter_screen(&mut self) -> anyhow::Result<()>;
    fn enable_paste(&mut self) -> anyhow::Result<()>;
    fn enable_mouse(&mut self) -> anyhow::Result<()>;
    fn disable_mouse(&mut self) -> anyhow::Result<()>;
    fn disable_raw(&mut self) -> anyhow::Result<()>;
    fn leave_screen(&mut self) -> anyhow::Result<()>;
    fn disable_paste(&mut self) -> anyhow::Result<()>;
    fn reset_cursor_style(&mut self) -> anyhow::Result<()>;
    fn show_cursor(&mut self) -> anyhow::Result<()>;
}
struct NativeLifecycle;
impl Lifecycle for NativeLifecycle {
    fn enable_raw(&mut self) -> anyhow::Result<()> {
        Ok(enable_raw_mode()?)
    }
    fn enter_screen(&mut self) -> anyhow::Result<()> {
        Ok(execute!(io::stdout(), EnterAlternateScreen)?)
    }
    fn enable_paste(&mut self) -> anyhow::Result<()> {
        Ok(execute!(io::stdout(), EnableBracketedPaste)?)
    }
    fn enable_mouse(&mut self) -> anyhow::Result<()> {
        Ok(execute!(io::stdout(), EnableMouseCapture)?)
    }
    fn disable_mouse(&mut self) -> anyhow::Result<()> {
        Ok(execute!(io::stdout(), DisableMouseCapture)?)
    }
    fn disable_raw(&mut self) -> anyhow::Result<()> {
        Ok(disable_raw_mode()?)
    }
    fn leave_screen(&mut self) -> anyhow::Result<()> {
        Ok(execute!(io::stdout(), LeaveAlternateScreen)?)
    }
    fn disable_paste(&mut self) -> anyhow::Result<()> {
        Ok(execute!(io::stdout(), DisableBracketedPaste)?)
    }
    fn reset_cursor_style(&mut self) -> anyhow::Result<()> {
        Ok(execute!(io::stdout(), SetCursorStyle::DefaultUserShape)?)
    }
    fn show_cursor(&mut self) -> anyhow::Result<()> {
        Ok(execute!(io::stdout(), crossterm::cursor::Show)?)
    }
}

struct Restore<'a, L: Lifecycle> {
    lifecycle: &'a mut L,
    active: bool,
    restored: bool,
}
impl<L: Lifecycle> Restore<'_, L> {
    fn restore(&mut self) -> anyhow::Result<()> {
        let result = set_modes(self.lifecycle, self.active);
        self.restored = result.is_ok();
        result
    }
}
impl<L: Lifecycle> Drop for Restore<'_, L> {
    fn drop(&mut self) {
        if !self.restored {
            let _ = self.restore();
        }
    }
}

fn set_modes(lifecycle: &mut impl Lifecycle, active: bool) -> anyhow::Result<()> {
    // Attempt every step, even when restoring an earlier mode fails.
    let results = if active {
        vec![
            lifecycle.enable_raw(),
            lifecycle.enter_screen(),
            lifecycle.enable_paste(),
            lifecycle.enable_mouse(),
        ]
    } else {
        vec![
            lifecycle.disable_mouse(),
            lifecycle.disable_raw(),
            lifecycle.leave_screen(),
            lifecycle.disable_paste(),
            lifecycle.reset_cursor_style(),
            lifecycle.show_cursor(),
        ]
    };
    results.into_iter().collect::<anyhow::Result<()>>()
}

fn restored_result<T>(
    result: anyhow::Result<T>,
    restored: anyhow::Result<()>,
) -> anyhow::Result<T> {
    match (result, restored) {
        (result, Ok(())) => result,
        (Ok(_), Err(error)) => Err(error.context("Terminal restoration failed")),
        (Err(error), Err(restore)) => {
            Err(error.context(format!("Couldn't restore the terminal either: {restore}")))
        }
    }
}

fn with_lifecycle<T>(
    lifecycle: &mut impl Lifecycle,
    body: impl FnOnce() -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let mut guard = Restore {
        lifecycle,
        active: false,
        restored: false,
    };
    let result = (|| {
        guard.lifecycle.enable_raw()?;
        guard.lifecycle.enter_screen()?;
        guard.lifecycle.enable_paste()?;
        guard.lifecycle.enable_mouse()?;
        body()
    })();
    restored_result(result, guard.restore())
}

/// External editor uses this SAME owned terminal lifecycle. There is no second
/// raw-mode owner or unsupervised runtime PTY. Parent clears/redraws its retained
/// Ratatui terminal after return; all application buffers remain mounted.
pub(crate) fn suspend_for_editor<T>(body: impl FnOnce() -> anyhow::Result<T>) -> anyhow::Result<T> {
    with_suspension(&mut NativeLifecycle, body)
}
fn with_suspension<T>(
    lifecycle: &mut impl Lifecycle,
    body: impl FnOnce() -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let mut guard = Restore {
        lifecycle,
        active: true,
        restored: false,
    };
    let result = set_modes(guard.lifecycle, false).and_then(|_| body());
    restored_result(result, guard.restore())
}

#[cfg(test)]
mod tests {
    use super::*;
    struct FixtureLifecycle {
        calls: Vec<&'static str>,
        fail: &'static str,
    }
    impl FixtureLifecycle {
        fn step(&mut self, name: &'static str) -> anyhow::Result<()> {
            self.calls.push(name);
            anyhow::ensure!(name != self.fail, "fixture {name} error");
            Ok(())
        }
    }
    impl Lifecycle for FixtureLifecycle {
        fn enable_raw(&mut self) -> anyhow::Result<()> {
            self.step("raw-on")
        }
        fn enter_screen(&mut self) -> anyhow::Result<()> {
            self.step("screen-on")
        }
        fn enable_paste(&mut self) -> anyhow::Result<()> {
            self.step("paste-on")
        }
        fn enable_mouse(&mut self) -> anyhow::Result<()> {
            self.step("mouse-on")
        }
        fn disable_mouse(&mut self) -> anyhow::Result<()> {
            self.step("mouse-off")
        }
        fn disable_raw(&mut self) -> anyhow::Result<()> {
            self.step("raw-off")
        }
        fn leave_screen(&mut self) -> anyhow::Result<()> {
            self.step("screen-off")
        }
        fn disable_paste(&mut self) -> anyhow::Result<()> {
            self.step("paste-off")
        }
        fn reset_cursor_style(&mut self) -> anyhow::Result<()> {
            self.step("cursor-default")
        }
        fn show_cursor(&mut self) -> anyhow::Result<()> {
            self.step("cursor-on")
        }
    }
    #[test]
    fn partial_enter_and_body_errors_restore_every_owned_mode() {
        for fail in ["raw-on", "screen-on", "paste-on", "mouse-on", "body"] {
            let mut lifecycle = FixtureLifecycle {
                calls: Vec::new(),
                fail,
            };
            let result: anyhow::Result<()> =
                with_lifecycle(&mut lifecycle, || anyhow::bail!("fixture body error"));
            assert!(result.is_err());
            assert_eq!(
                &lifecycle.calls[lifecycle.calls.len() - 6..],
                &[
                    "mouse-off",
                    "raw-off",
                    "screen-off",
                    "paste-off",
                    "cursor-default",
                    "cursor-on"
                ]
            );
        }
    }
    #[test]
    fn restoration_errors_do_not_skip_later_cleanup_and_drop_retries() {
        for fail in [
            "mouse-off",
            "raw-off",
            "screen-off",
            "paste-off",
            "cursor-default",
            "cursor-on",
        ] {
            let mut lifecycle = FixtureLifecycle {
                calls: Vec::new(),
                fail,
            };
            let result = with_lifecycle(&mut lifecycle, || Ok(()));
            assert!(result.is_err());
            assert_eq!(
                &lifecycle.calls[4..],
                &[
                    "mouse-off",
                    "raw-off",
                    "screen-off",
                    "paste-off",
                    "cursor-default",
                    "cursor-on",
                    "mouse-off",
                    "raw-off",
                    "screen-off",
                    "paste-off",
                    "cursor-default",
                    "cursor-on"
                ]
            );
        }
    }
    #[test]
    fn actual_input_adapter_error_restores_after_production_draw() {
        struct FailedInput;
        impl InputSource for FailedInput {
            fn next_event(&mut self, _: Duration) -> anyhow::Result<Option<Event>> {
                anyhow::bail!("fixture input read failed")
            }
        }
        let state = TuiState {
            connection: crate::connection::Session::new(
                kanto_client::http::HttpConnection::new("http://localhost:8192", "fixture-token")
                    .unwrap()
                    .into(),
                kanto_client::connection::ResourceContext {
                    runtime_id: "fixture".into(),
                    principal_id: "fixture".into(),
                    project_directory_id: None,
                },
            ),
            runtime: None,
            no_color: true,
            access: None,
            codemode: kanto_contracts::configuration::Codemode::Only,
        };
        let mut app = TuiApp::new(state);
        app.selected_mut().editor.insert("kept draft");
        let revision = app.selected().editor.revision();
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        let mut lifecycle = FixtureLifecycle {
            calls: Vec::new(),
            fail: "never",
        };
        let result = with_lifecycle(&mut lifecycle, || {
            run_loop(&mut terminal, &mut app, &mut FailedInput)
        });
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("input read failed"));
        assert_eq!(app.selected().editor.text(), "kept draft");
        assert_eq!(app.selected().editor.revision(), revision);
        assert_eq!(
            &lifecycle.calls[4..],
            &[
                "mouse-off",
                "raw-off",
                "screen-off",
                "paste-off",
                "cursor-default",
                "cursor-on"
            ]
        );
        assert!(terminal
            .backend()
            .buffer()
            .content
            .iter()
            .any(|cell| cell.symbol() == "k"));
    }

    #[test]
    fn cursor_style_failure_restores_default_shape_and_all_other_owned_modes() {
        struct FailedStyle;
        impl InputSource for FailedStyle {
            fn set_cursor_style(&mut self, style: SetCursorStyle) -> anyhow::Result<()> {
                assert_eq!(
                    style,
                    SetCursorStyle::SteadyBar,
                    "the composer requests an insertion caret"
                );
                anyhow::bail!("fixture cursor style failed")
            }
            fn next_event(&mut self, _: Duration) -> anyhow::Result<Option<Event>> {
                panic!("input cannot run after cursor output failed")
            }
        }
        let mut app = TuiApp::new(TuiState {
            connection: crate::connection::Session::new(
                kanto_client::http::HttpConnection::new("http://127.0.0.1:1", "fixture")
                    .unwrap()
                    .into(),
                kanto_client::connection::ResourceContext {
                    runtime_id: "fixture".into(),
                    principal_id: "fixture".into(),
                    project_directory_id: None,
                },
            ),
            runtime: None,
            no_color: true,
            access: None,
            codemode: kanto_contracts::configuration::Codemode::Only,
        });
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        let mut lifecycle = FixtureLifecycle {
            calls: Vec::new(),
            fail: "never",
        };
        let result = with_lifecycle(&mut lifecycle, || {
            run_loop(&mut terminal, &mut app, &mut FailedStyle)
        });
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("cursor style failed"));
        assert_eq!(
            &lifecycle.calls[4..],
            &[
                "mouse-off",
                "raw-off",
                "screen-off",
                "paste-off",
                "cursor-default",
                "cursor-on"
            ]
        );
    }

    #[test]
    fn external_editor_error_and_partial_suspend_restore_all_tui_modes() {
        for fail in [
            "never",
            "mouse-off",
            "raw-off",
            "screen-off",
            "paste-off",
            "cursor-default",
            "cursor-on",
        ] {
            let mut lifecycle = FixtureLifecycle {
                calls: Vec::new(),
                fail,
            };
            let mut started = false;
            let result: anyhow::Result<()> = with_suspension(&mut lifecycle, || {
                started = true;
                anyhow::bail!("editor error")
            });
            assert!(result.is_err());
            assert_eq!(started, fail == "never");
            assert_eq!(
                &lifecycle.calls[6..],
                &["raw-on", "screen-on", "paste-on", "mouse-on"]
            );
        }
    }
    #[test]
    fn external_editor_unwind_resumes_and_resume_errors_try_every_mode() {
        let mut lifecycle = FixtureLifecycle {
            calls: Vec::new(),
            fail: "never",
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _: anyhow::Result<()> = with_suspension(&mut lifecycle, || panic!("editor panic"));
        }));
        assert!(result.is_err());
        assert_eq!(
            &lifecycle.calls[6..],
            &["raw-on", "screen-on", "paste-on", "mouse-on"]
        );
        for fail in ["raw-on", "screen-on", "paste-on", "mouse-on"] {
            let mut lifecycle = FixtureLifecycle {
                calls: Vec::new(),
                fail,
            };
            assert!(with_suspension(&mut lifecycle, || Ok(())).is_err());
            assert_eq!(
                &lifecycle.calls[6..],
                &[
                    "raw-on",
                    "screen-on",
                    "paste-on",
                    "mouse-on",
                    "raw-on",
                    "screen-on",
                    "paste-on",
                    "mouse-on"
                ]
            );
        }
    }
    #[test]
    fn successful_restore_is_not_replayed_by_drop() {
        let mut lifecycle = FixtureLifecycle {
            calls: Vec::new(),
            fail: "never",
        };
        assert_eq!(with_lifecycle(&mut lifecycle, || Ok(7)).unwrap(), 7);
        assert_eq!(lifecycle.calls.len(), 10);
    }
}
