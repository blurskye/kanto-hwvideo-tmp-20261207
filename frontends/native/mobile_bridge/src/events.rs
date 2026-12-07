//! A machine's live changes, pushed to the app as one stream per machine. The retry
//! and waiting live in `kanto-client`; this maps what it says to the values the app shows.

use crate::{
    api::{MachineUpdate, PhoneChangeDomain},
    frb_generated::StreamSink,
    machines::describe,
};
use kanto_client::{
    connection::ClientError,
    events::{subscribe, tokio_sleeper, Update},
    machines_client,
};
use kanto_contracts::events::{AppEvent, ChangeDomain};

pub(crate) async fn watch(machine_id: String, sink: StreamSink<MachineUpdate>) {
    let watched_machine = machine_id.clone();
    let mut events = subscribe(
        move || {
            machines_client::saved_connection(&machine_id).map_err(|error| {
                if error.is::<machines_client::MachineNotPaired>() {
                    ClientError::Refused {
                        status: 404,
                        message: describe(error),
                    }
                } else {
                    ClientError::Offline
                }
            })
        },
        tokio_sleeper(),
    );
    while let Some(update) = events.next().await {
        let Some(update) = map(&watched_machine, update) else {
            continue;
        };
        if sink.add(update).is_err() {
            return;
        }
    }
}

fn map(machine_id: &str, update: Update) -> Option<MachineUpdate> {
    Some(match update {
        Update::Event(AppEvent::AttentionChanged { count }) => {
            MachineUpdate::AttentionChanged { count }
        }
        Update::Event(AppEvent::RunChanged {
            run_id,
            chat_id,
            status,
            step,
        }) => MachineUpdate::RunChanged {
            run_id,
            chat_id,
            status: status.as_str().to_owned(),
            step,
        },
        Update::Event(AppEvent::RunSettled { run_id, .. }) => MachineUpdate::RunSettled { run_id },
        // The client never hands a heartbeat on; it only proves the link is alive.
        Update::Event(AppEvent::Heartbeat) => return None,
        Update::Event(AppEvent::WorkersChanged { chat_id }) => {
            MachineUpdate::WorkersChanged { chat_id }
        }
        Update::Event(AppEvent::DataChanged { domain }) => MachineUpdate::DataChanged {
            machine_id: machine_id.to_owned(),
            domain: match domain {
                ChangeDomain::All => PhoneChangeDomain::All,
                ChangeDomain::Accounts => PhoneChangeDomain::Accounts,
                ChangeDomain::Catalog => PhoneChangeDomain::Catalog,
                ChangeDomain::Configuration => PhoneChangeDomain::Configuration,
                ChangeDomain::Pools => PhoneChangeDomain::Pools,
                ChangeDomain::Usage => PhoneChangeDomain::Usage,
                ChangeDomain::Extensions => PhoneChangeDomain::Extensions,
                ChangeDomain::Hooks => PhoneChangeDomain::Hooks,
                ChangeDomain::Secrets => PhoneChangeDomain::Secrets,
                ChangeDomain::Machines => PhoneChangeDomain::Machines,
                ChangeDomain::Sidebar => PhoneChangeDomain::Sidebar,
                ChangeDomain::Notifications => PhoneChangeDomain::Notifications,
                ChangeDomain::SavedFiles => PhoneChangeDomain::SavedFiles,
                ChangeDomain::ToolPolicy => PhoneChangeDomain::ToolPolicy,
            },
        },
        Update::Reconnecting { error, .. } => MachineUpdate::Reconnecting {
            reason: describe(error),
        },
        Update::Ended(error) => MachineUpdate::Ended {
            reason: describe(error),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_push_maps_to_what_the_app_shows() {
        assert_eq!(
            map("m", Update::Event(AppEvent::AttentionChanged { count: 3 })),
            Some(MachineUpdate::AttentionChanged { count: 3 })
        );
        assert_eq!(
            map(
                "m",
                Update::Event(AppEvent::RunChanged {
                    run_id: "r".into(),
                    chat_id: 4,
                    status: kanto_contracts::runs::RunLifecycleState::Failed,
                    step: Some("Reading".into()),
                })
            ),
            Some(MachineUpdate::RunChanged {
                run_id: "r".into(),
                chat_id: 4,
                status: "failed".into(),
                step: Some("Reading".into()),
            })
        );
        assert!(matches!(
            map("m", Update::Ended(ClientError::Unauthorized)),
            Some(MachineUpdate::Ended { .. })
        ));
        assert_eq!(
            map("m", Update::Event(AppEvent::WorkersChanged { chat_id: 4 })),
            Some(MachineUpdate::WorkersChanged { chat_id: 4 })
        );
        assert_eq!(map("m", Update::Event(AppEvent::Heartbeat)), None);
    }

    #[test]
    fn data_changes_are_only_a_machine_and_domain() {
        for (domain, expected) in [
            (ChangeDomain::All, PhoneChangeDomain::All),
            (ChangeDomain::Accounts, PhoneChangeDomain::Accounts),
            (ChangeDomain::Catalog, PhoneChangeDomain::Catalog),
            (ChangeDomain::Pools, PhoneChangeDomain::Pools),
            (ChangeDomain::Usage, PhoneChangeDomain::Usage),
            (ChangeDomain::Extensions, PhoneChangeDomain::Extensions),
            (ChangeDomain::Hooks, PhoneChangeDomain::Hooks),
            (ChangeDomain::Secrets, PhoneChangeDomain::Secrets),
            (ChangeDomain::Machines, PhoneChangeDomain::Machines),
            (ChangeDomain::Sidebar, PhoneChangeDomain::Sidebar),
            (ChangeDomain::SavedFiles, PhoneChangeDomain::SavedFiles),
            (
                ChangeDomain::Notifications,
                PhoneChangeDomain::Notifications,
            ),
            (ChangeDomain::ToolPolicy, PhoneChangeDomain::ToolPolicy),
        ] {
            assert_eq!(
                map("m", Update::Event(AppEvent::DataChanged { domain })),
                Some(MachineUpdate::DataChanged {
                    machine_id: "m".into(),
                    domain: expected,
                })
            );
        }
    }
}
