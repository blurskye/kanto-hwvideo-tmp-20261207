//! Separate listener owned by the installed daemon. Saving Settings changes
//! the requested address; no settings request owns a socket or public API.
use dioxus::server::axum;
use kanto_runtime::{model_serving, resources::RuntimeResources};
use std::{net::SocketAddr, time::Duration};

pub(crate) async fn run(resources: &RuntimeResources) {
    let lifecycle = &resources.handles.lifecycle;
    let mut ticks = tokio::time::interval(Duration::from_secs(2));
    let mut current: Option<(SocketAddr, tokio::task::JoinHandle<()>)> = None;
    loop {
        tokio::select! {
            () = lifecycle.wait_for_stop() => break,
            _ = ticks.tick() => {}
        }
        let desired = model_serving::listen_address(resources)
            .await
            .unwrap_or(None);
        if current
            .as_ref()
            .is_some_and(|(address, task)| Some(*address) == desired && !task.is_finished())
        {
            continue;
        }
        if let Some((_, task)) = current.take() {
            task.abort();
            let _ = task.await;
        }
        let Some(address) = desired else {
            continue;
        };
        match tokio::net::TcpListener::bind(address).await {
            Ok(listener) => {
                let app = kanto_api::host::model_serving::router(resources.clone(), address);
                current = Some((
                    address,
                    tokio::spawn(async move {
                        if let Err(error) = axum::serve(listener, app).await {
                            eprintln!("Model serving listener failed: {error}");
                        }
                    }),
                ));
            }
            Err(error) => eprintln!("Model serving port {address} unavailable: {error}"),
        }
    }
    if let Some((_, task)) = current {
        task.abort();
        let _ = task.await;
    }
}
