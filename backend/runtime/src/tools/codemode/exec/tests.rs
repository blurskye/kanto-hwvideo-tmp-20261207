use super::*;

#[tokio::test(start_paused = true)]
async fn script_deadline_is_rechecked_after_waiting_for_authority() {
    let (enter, entered) = tokio::sync::oneshot::channel();
    let (release, released) = tokio::sync::oneshot::channel();
    let signals = std::sync::Mutex::new(Some((enter, released)));
    let inherited: crate::projects::effect::LiveAuthority = std::sync::Arc::new(move || {
        let (enter, released) = signals.lock().unwrap().take().unwrap();
        Box::pin(async move {
            enter.send(()).unwrap();
            released.await.unwrap();
            Ok(())
        })
    });
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let check =
        crate::tools::dispatch::scope_effect(inherited, async { script_authority(deadline) }).await;
    let (result, ()) = tokio::join!(check(), async {
        entered.await.unwrap();
        tokio::time::advance(Duration::from_secs(11)).await;
        release.send(()).unwrap();
    });
    assert_eq!(
        result.unwrap_err().to_string(),
        "Script stopped; no new operation started."
    );
}
