//! A chat's own desktop: start it, watch its pictures and, while you hold it, click and type.
use crate::{
    api::{PhoneDesktopAction, PhoneDesktopKey, PhoneDesktopView},
    machines::{self, describe},
};
use kanto_contracts::desktops::{
    DesktopAction, DesktopKey, DesktopReply, DesktopRequest, DesktopState,
};

pub(crate) async fn act(
    machine_id: String,
    chat_id: i64,
    bot_id: Option<String>,
    action: PhoneDesktopAction,
) -> Result<PhoneDesktopView, String> {
    let request = DesktopRequest {
        chat_id,
        bot_id,
        action: action.into(),
    };
    let reply = machines::connection(&machine_id)?
        .desktop(request)
        .await
        .map_err(describe)?;
    Ok(view(reply))
}

impl From<PhoneDesktopAction> for DesktopAction {
    fn from(action: PhoneDesktopAction) -> Self {
        match action {
            PhoneDesktopAction::Start => Self::Start,
            PhoneDesktopAction::View => Self::View,
            PhoneDesktopAction::Take { session_id } => Self::Take { session_id },
            PhoneDesktopAction::Release { session_id, lease } => {
                Self::Release { session_id, lease }
            }
            PhoneDesktopAction::Frame { session_id } => Self::Frame { session_id },
            PhoneDesktopAction::Click {
                session_id,
                lease,
                x,
                y,
            } => Self::Click {
                session_id,
                lease,
                x,
                y,
            },
            PhoneDesktopAction::Type {
                session_id,
                lease,
                text,
            } => Self::Type {
                session_id,
                lease,
                text,
            },
            PhoneDesktopAction::Press {
                session_id,
                lease,
                key,
            } => Self::Press {
                session_id,
                lease,
                key: key.into(),
            },
            PhoneDesktopAction::Stop { session_id } => Self::Stop { session_id },
        }
    }
}

impl From<PhoneDesktopKey> for DesktopKey {
    fn from(key: PhoneDesktopKey) -> Self {
        match key {
            PhoneDesktopKey::Enter => Self::Enter,
            PhoneDesktopKey::Escape => Self::Escape,
            PhoneDesktopKey::Tab => Self::Tab,
            PhoneDesktopKey::Backspace => Self::Backspace,
            PhoneDesktopKey::Delete => Self::Delete,
            PhoneDesktopKey::Left => Self::Left,
            PhoneDesktopKey::Right => Self::Right,
            PhoneDesktopKey::Up => Self::Up,
            PhoneDesktopKey::Down => Self::Down,
        }
    }
}

fn view(reply: DesktopReply) -> PhoneDesktopView {
    let view = reply.view;
    PhoneDesktopView {
        state: match view.state {
            DesktopState::Stopped => "stopped",
            DesktopState::Starting => "starting",
            DesktopState::Running => "running",
            DesktopState::Stopping => "stopping",
            DesktopState::Failed => "failed",
            DesktopState::Unavailable => "unavailable",
        }
        .into(),
        session_id: view.session_id,
        human_holding: view.human_holding,
        lease: view.lease,
        agent_busy: view.agent_busy,
        warning: view.warning,
        jpeg: reply.jpeg,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::desktops::DesktopView;

    #[test]
    fn a_frame_reply_keeps_its_picture_and_names_its_state() {
        let shown = view(DesktopReply {
            view: DesktopView {
                state: DesktopState::Running,
                session_id: Some("desktop-1".into()),
                human_holding: true,
                lease: Some("lease".into()),
                agent_busy: false,
                warning: None,
            },
            jpeg: Some("/9j/".into()),
        });
        assert_eq!(shown.state, "running");
        assert_eq!(shown.session_id.as_deref(), Some("desktop-1"));
        assert!(shown.human_holding);
        assert_eq!(shown.jpeg.as_deref(), Some("/9j/"));
    }

    #[test]
    fn input_keeps_its_session_lease_and_key() {
        let action: DesktopAction = PhoneDesktopAction::Press {
            session_id: "desktop-1".into(),
            lease: "lease".into(),
            key: PhoneDesktopKey::Backspace,
        }
        .into();
        assert!(matches!(
            action,
            DesktopAction::Press { session_id, lease, key: DesktopKey::Backspace }
                if session_id == "desktop-1" && lease == "lease"
        ));
    }
}
