//! Observe and control the runtime's shared sandbox browser, never a separate phone browser.
use crate::{
    api::{
        PhoneBrowserAction, PhoneBrowserTab, PhoneBrowserUpdate, PhoneBrowserView,
        PhoneBrowserWaiting,
    },
    frb_generated::StreamSink,
    live,
    machines::{self, describe},
};
use kanto_client::{
    browser_sessions::{BrowserEvents, BrowserSessionConnection},
    native::NativeConnection,
};
use kanto_contracts::browser::*;
use std::sync::{Arc, Mutex};

pub(crate) async fn profiles(machine_id: String) -> Result<String, String> {
    let connection = machines::connection(&machine_id)?;
    let roster = connection
        .browser_profiles()
        .await
        .map_err(describe)?
        .map_err(|error| error.to_string())?;
    serde_json::to_string(&roster).map_err(|error| error.to_string())
}

pub(crate) async fn change_profiles(
    machine_id: String,
    request_json: String,
) -> Result<String, String> {
    let request = serde_json::from_str(&request_json).map_err(|error| error.to_string())?;
    let connection = machines::connection(&machine_id)?;
    let roster = connection
        .change_browser_profiles(request)
        .await
        .map_err(describe)?
        .map_err(|error| error.to_string())?;
    serde_json::to_string(&roster).map_err(|error| error.to_string())
}

/// Clears history, saved tabs and caches of the owner's profiles and closes their sessions.
/// Sign-ins, site storage and downloads stay.
pub(crate) async fn clear_data(machine_id: String) -> Result<u32, String> {
    let cleared = machines::connection(&machine_id)?
        .clear_browsing_data()
        .await
        .map_err(describe)?
        .map_err(|error| error.to_string())?;
    Ok(cleared.profiles)
}

fn view(value: BrowserSessionView) -> PhoneBrowserView {
    PhoneBrowserView {
        session: value.session,
        revision: value.revision,
        tabs: value
            .tabs
            .into_iter()
            .map(|tab| PhoneBrowserTab {
                id: tab.id,
                url: tab.url,
                title: tab.title,
                active: tab.active,
                can_go_back: tab.can_go_back,
                can_go_forward: tab.can_go_forward,
            })
            .collect(),
        url: value.url,
        title: value.title,
        lease: value
            .input_lease
            .filter(|_| value.holds_input)
            .map(|lease| lease.0.to_vec())
            .unwrap_or_default(),
        detail: value.detail,
        agent_grant: Some(value.agent_grant.as_str().into()),
        running: Some(value.phase == BrowserPhase::Running),
        held_elsewhere: Some(value.input_owner == BrowserInputOwner::Person && !value.holds_input),
        agent_busy: Some(value.agent_busy),
        viewport_width: value.viewport_width,
        viewport_height: value.viewport_height,
        waiting_for_you: value.waiting_for_you.map(|asked| PhoneBrowserWaiting {
            chat_id: asked.chat_id,
            bot_id: asked.bot_id,
        }),
    }
}
pub(crate) fn lease(bytes: Vec<u8>) -> Result<BrowserInputLease, String> {
    Ok(BrowserInputLease(bytes.try_into().map_err(|_| {
        "Take control of the browser before sending input.".to_owned()
    })?))
}
async fn call(
    machine_id: &str,
    profile: &str,
    action: BrowserSessionAction,
) -> Result<PhoneBrowserView, String> {
    let connection = machines::connection(machine_id)?;
    let value = connection
        .browser_session(BrowserSessionRequest {
            profile: profile.into(),
            action,
        })
        .await
        .map_err(describe)?
        .map_err(|error| error.to_string())?;
    Ok(view(value))
}
pub(crate) async fn control(
    machine_id: String,
    profile: String,
    take: bool,
    bytes: Vec<u8>,
) -> Result<PhoneBrowserView, String> {
    let control = if take {
        BrowserControl::Take
    } else {
        BrowserControl::Release {
            lease: lease(bytes)?,
        }
    };
    call(
        &machine_id,
        &profile,
        BrowserSessionAction::Control { control },
    )
    .await
}
fn tab_target(target: &str) -> Result<(u64, u32), String> {
    let (session, tab) = target.split_once(':').ok_or("Choose a tab.")?;
    Ok((
        session.parse().map_err(|_| "Choose a tab.")?,
        tab.parse().map_err(|_| "Choose a tab.")?,
    ))
}

fn history_command(target: &str, forward: bool) -> Result<BrowserCommand, String> {
    let (session, tab) = tab_target(target)?;
    let command = BrowserCommand::TraverseHistory {
        session,
        tab,
        forward,
    };
    command.validate().map_err(|error| error.to_string())?;
    Ok(command)
}

pub(crate) async fn input(
    machine_id: String,
    profile: String,
    bytes: Vec<u8>,
    action: PhoneBrowserAction,
    text: String,
    x: f64,
    y: f64,
) -> Result<PhoneBrowserView, String> {
    let command = match action {
        PhoneBrowserAction::NewTab => BrowserCommand::NewTab { url: None },
        PhoneBrowserAction::SelectTab => BrowserCommand::SelectTab {
            tab: text
                .parse()
                .map_err(|_| "Invalid browser tab.".to_owned())?,
        },
        PhoneBrowserAction::CloseTab => BrowserCommand::CloseTab {
            tab: text
                .parse()
                .map_err(|_| "Invalid browser tab.".to_owned())?,
        },
        PhoneBrowserAction::Back => history_command(&text, false)?,
        PhoneBrowserAction::Forward => history_command(&text, true)?,
        PhoneBrowserAction::Reload => BrowserCommand::Press { key: "F5".into() },
        PhoneBrowserAction::Navigate => BrowserCommand::Navigate {
            url: text,
            target: None,
        },
        PhoneBrowserAction::Click => {
            let (session, tab) = tab_target(&text)?;
            BrowserCommand::ClickAtTab { session, tab, x, y }
        }
        PhoneBrowserAction::Type => BrowserCommand::Type { text },
        PhoneBrowserAction::ScrollUp | PhoneBrowserAction::ScrollDown => {
            let (session, tab) = tab_target(&text)?;
            let dy = if matches!(action, PhoneBrowserAction::ScrollUp) {
                -600
            } else {
                600
            };
            BrowserCommand::WheelOnTab {
                session,
                tab,
                dx: 0,
                dy,
            }
        }
        PhoneBrowserAction::Press => BrowserCommand::Press { key: text },
    };
    call(
        &machine_id,
        &profile,
        BrowserSessionAction::Input {
            lease: lease(bytes)?,
            command,
        },
    )
    .await
}
pub(crate) async fn set_grant(
    machine_id: String,
    profile: String,
    grant: String,
) -> Result<String, String> {
    let grant = BrowserGrant::parse(&grant).ok_or("Invalid browser grant.")?;
    let connection = machines::connection(&machine_id)?;
    let confirmed = connection
        .set_browser_grant(profile, grant)
        .await
        .map_err(describe)?
        .map_err(|error| error.to_string())?;
    Ok(confirmed.as_str().to_owned())
}

/// What a watch's live picture talks to the app and the runtime through.
fn live_link(
    connection: NativeConnection,
    profile: String,
    sink: StreamSink<PhoneBrowserUpdate>,
) -> live::Link {
    let sink = Mutex::new(sink);
    let (key_connection, key_profile) = (connection.clone(), profile.clone());
    live::Link {
        report: Box::new(move |update| {
            let _ = sink
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .add(update);
        }),
        ask_key: Arc::new(move || {
            let request = kanto_client::browser_live::request_key_picture(
                key_connection.clone(),
                key_profile.clone(),
            );
            crate::runtime::spawn_quietly(async move {
                let _ = request.await;
            });
        }),
        open_peer: Box::new(move |session, viewer| {
            let (channel, peer) = kanto_client::browser_live::open(
                connection.clone(),
                profile.clone(),
                session,
                viewer,
            );
            Some((channel, crate::runtime::spawn_detached(peer)))
        }),
    }
}

pub(crate) async fn watch(
    machine_id: String,
    profile: String,
    live: Arc<live::Live>,
    sink: StreamSink<PhoneBrowserUpdate>,
) {
    let result = async {
        call(&machine_id, &profile, BrowserSessionAction::Open).await?;
        let connection = machines::connection(&machine_id)?;
        let mut events = connection
            .browser_session_stream(profile.clone())
            .await
            .map_err(describe)?;
        let watch = live.begin(live_link(
            NativeConnection::from(connection.clone()),
            profile,
            sink.clone(),
        ));
        let id = watch.id();
        while let Some(event) = events.next().await.map_err(describe)? {
            let update = match event {
                BrowserStreamEvent::Status {
                    view: value,
                    viewer,
                } => {
                    let running = value.phase == BrowserPhase::Running;
                    live.status(id, value.session, running, viewer);
                    PhoneBrowserUpdate::View { view: view(value) }
                }
                BrowserStreamEvent::Frame {
                    tab,
                    data,
                    width,
                    height,
                    replayed,
                    ..
                } => {
                    if !live.frame(id) {
                        continue;
                    }
                    PhoneBrowserUpdate::Frame {
                        tab,
                        data,
                        width,
                        height,
                        replayed,
                    }
                }
                BrowserStreamEvent::Ended { detail } => return Err(detail),
                BrowserStreamEvent::Sound { data } => PhoneBrowserUpdate::Audio {
                    data,
                    sample_rate: 48000,
                    channels: 2,
                },
                event @ BrowserStreamEvent::Video { .. } => {
                    live.video(id, event);
                    continue;
                }
                BrowserStreamEvent::Wheel(_) | BrowserStreamEvent::Layer { .. } => continue,
                BrowserStreamEvent::Gap { missed } => {
                    live.video(id, BrowserStreamEvent::Gap { missed });
                    PhoneBrowserUpdate::Gap
                }
            };
            if sink.add(update).is_err() {
                return Ok(());
            }
        }
        Err("The browser connection closed. Reconnect to continue.".to_owned())
    }
    .await;
    if let Err(message) = result {
        let _ = sink.add(PhoneBrowserUpdate::Error { message });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_commands_require_the_observed_session_and_tab() {
        assert!(matches!(
            history_command("41:7", true),
            Ok(BrowserCommand::TraverseHistory {
                session: 41,
                tab: 7,
                forward: true
            })
        ));
        for target in ["", "7", "41:0", "41:7:8"] {
            assert!(history_command(target, false).is_err());
        }
    }
}
