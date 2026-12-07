//! Real desktop lifecycle on a disposable installation and an operator-built image.
use super::*;
use crate::storage::db::test_support::{self, Fixture};
use kanto_contracts::browser::BrowserVideoPart;

fn desktop(action: DesktopAction) -> DesktopRequest {
    DesktopRequest {
        chat_id: 1,
        bot_id: None,
        action,
    }
}

async fn wait_for(
    caller: &AuthenticatedCaller,
    pending: DesktopState,
    expected: DesktopState,
    deadline: Duration,
) -> Result<DesktopView> {
    time::timeout(deadline, async {
        loop {
            let view = request(caller, desktop(DesktopAction::View)).await?.view;
            if view.state == expected {
                return Ok(view);
            }
            ensure!(
                view.state == pending,
                "Unexpected desktop state: {:?}",
                view.state
            );
            time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .with_context(|| format!("Desktop did not reach {expected:?}"))?
}

async fn exercise(caller: &AuthenticatedCaller, second: &AuthenticatedCaller) -> Result<()> {
    let start = request(caller, desktop(DesktopAction::Start)).await?.view;
    ensure!(
        matches!(start.state, DesktopState::Starting | DesktopState::Running),
        "Desktop launch refused: {:?} ({:?})",
        start.state,
        start.warning
    );
    let session_id = start.session_id.context("Missing desktop session ID")?;
    let running = wait_for(
        caller,
        DesktopState::Starting,
        DesktopState::Running,
        Duration::from_secs(45),
    )
    .await?;
    ensure!(running.session_id.as_deref() == Some(session_id.as_str()));

    let frame = request(
        caller,
        desktop(DesktopAction::Frame {
            session_id: session_id.clone(),
        }),
    )
    .await?;
    let jpeg = data_encoding::BASE64.decode(
        frame
            .jpeg
            .as_deref()
            .context("Missing desktop JPEG")?
            .as_bytes(),
    )?;
    ensure!(jpeg.len() <= 512 * 1024 && jpeg.starts_with(&[0xff, 0xd8]));
    ensure!(jpeg.ends_with(&[0xff, 0xd9]), "Truncated desktop JPEG");

    let mut video = subscribe(
        caller,
        DesktopStreamRequest {
            chat_id: 1,
            bot_id: None,
            session_id: session_id.clone(),
        },
    )
    .await?;
    for expected in [BrowserVideoPart::Config, BrowserVideoPart::Key] {
        let packet = time::timeout(Duration::from_secs(8), video.recv()).await?;
        ensure!(
            matches!(
                packet,
                Some(BrowserStreamEvent::Video {
                    part, width: 1024, height: 768, hidden: false, ref data, ..
                }) if part == expected && !data.is_empty()
            ),
            "Expected {expected:?} from the same decoder as browser video"
        );
    }
    drop(video);

    let take = || {
        desktop(DesktopAction::Take {
            session_id: session_id.clone(),
        })
    };
    let taken = request(caller, take()).await?.view;
    ensure!(taken.human_holding);
    let lease = taken.lease.context("Take did not return a lease")?;
    let other_view = request(second, desktop(DesktopAction::View)).await?.view;
    ensure!(other_view.human_holding && other_view.lease.is_none());
    ensure!(
        request(second, take()).await.is_err(),
        "Another login took a held lease"
    );

    let press = || {
        desktop(DesktopAction::Press {
            session_id: session_id.clone(),
            lease: lease.clone(),
            key: DesktopKey::Tab,
        })
    };
    ensure!(
        request(second, press()).await.is_err(),
        "A different login reused the lease"
    );
    request(caller, press())
        .await
        .context("Lease-bound Tab input failed")?;
    let release = desktop(DesktopAction::Release {
        session_id: session_id.clone(),
        lease: lease.clone(),
    });
    let released = request(caller, release).await?.view;
    ensure!(!released.human_holding && released.lease.is_none());
    ensure!(
        request(caller, press()).await.is_err(),
        "Handback left input enabled"
    );
    ensure!(
        request(second, take()).await?.view.lease.is_some(),
        "Handback did not free control"
    );

    // View polls are not activity; the container must still settle after the idle deadline.
    wait_for(
        caller,
        DesktopState::Running,
        DesktopState::Stopped,
        IDLE + Duration::from_secs(25),
    )
    .await?;
    ensure!(
        request(caller, press()).await.is_err(),
        "Stopped desktop accepted input"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires a rootless Podman builder and a locally built KANTO_DESKTOP_IMAGE"]
async fn podman_desktop_smoke() -> Result<()> {
    ensure!(
        std::env::var_os("KANTO_DESKTOP_IMAGE").is_some(),
        "Set KANTO_DESKTOP_IMAGE to the trusted smoke image"
    );
    let fixture = Fixture::sqlite().await;
    let caller = test_support::owner_caller(&fixture.database, &fixture.root).await;
    let second = crate::identity::caller::test_support::caller(caller.resources(), "owner").await?;

    // Settle owned work even when an assertion fails after launch.
    let result = exercise(&caller, &second).await;
    let shutdown = caller
        .resources()
        .shutdown_owned_work(Duration::from_secs(30))
        .await;
    ensure!(
        shutdown.clean(),
        "Desktop smoke did not cleanly shut down: {result:?}"
    );
    result
}
