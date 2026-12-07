use super::*;
use kanto_client::{connection::RuntimeConnection, http::HttpConnection};
use kanto_contracts::configuration::Configuration;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn machine(name: &str, partial: bool) -> (Session, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let name = name.to_owned();
    let runtime_id = "same-installation".to_owned();
    let server = tokio::spawn(async move {
        let configuration = Configuration {
            revision: 1,
            machine_name: Some(name.clone()),
            ..Default::default()
        };
        let config = serde_json::to_value(configuration).unwrap();
        let run = |id: &str, title: &str, created_at: i64, settled_at: Option<i64>| {
            json!({
                "run_id": id, "chat_id": 1, "parent_run_id": null, "kind": "chat",
                "title": title, "agent_id": null, "model": null, "project_id": "1",
                "bot_id": null, "origin": {"type": "session"}, "created_at": created_at,
                "settled_at": settled_at,
                "status": if settled_at.is_some() { "completed" } else { "running" },
                "worker_count": 0, "step": null, "report": null
            })
        };
        let mut history_pages = 0;
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let header_end = loop {
                let mut bytes = [0; 4096];
                let n = stream.read(&mut bytes).await.unwrap();
                assert!(n > 0);
                request.extend_from_slice(&bytes[..n]);
                if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                    break end + 4;
                }
            };
            let headers = String::from_utf8_lossy(&request[..header_end]).to_string();
            let path = headers.split_whitespace().nth(1).unwrap();
            let length: usize = headers
                .lines()
                .find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    key.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse().unwrap())
                })
                .unwrap_or(0);
            while request.len() < header_end + length {
                let mut bytes = [0; 4096];
                let n = stream.read(&mut bytes).await.unwrap();
                assert!(n > 0);
                request.extend_from_slice(&bytes[..n]);
            }
            let request: Value = if length == 0 {
                Value::Null
            } else {
                serde_json::from_slice(&request[header_end..]).unwrap()
            };
            let value = match path {
                "/api/app/configuration/load" | "/api/app/projects" if partial => {
                    stream
                        .write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .await
                        .unwrap();
                    continue;
                }
                "/api/app/configuration/load" => config.clone(),
                "/api/bots/list" => json!({"bots":[], "next":null}),
                "/api/app/projects" => json!([
                    {"id":1,"title":format!("{name} project"),"location":"workspace"}
                ]),
                "/api/workspaces/list" => {
                    json!([{"id":"directory-id","label":"Workspace","path":"workspace","record_id":1}])
                }
                "/api/settings/schedules/list" => json!({"schedules":[],"next_after":null}),
                "/api/runs/list" if request["request"]["active_only"] == true => {
                    assert_eq!(
                        request,
                        json!({"request":{"from":0,"to":1000,"before":null,"limit":200,"active_only":true}})
                    );
                    json!({
                        "runs":[run("same-run", &format!("{name} chat"), 600, None)],
                        "next_before":null
                    })
                }
                "/api/runs/list" => {
                    let first = history_pages == 0;
                    assert_eq!(
                        request,
                        json!({"request":{"from":100,"to":1000,"before":if first { None } else { Some(600) },"limit":200}})
                    );
                    history_pages += 1;
                    if first {
                        json!({
                            "runs":[run("same-run", &format!("{name} chat"), 600, None)],
                            "next_before":600
                        })
                    } else if partial {
                        stream
                            .write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await
                            .unwrap();
                        continue;
                    } else {
                        json!({
                            "runs":[run("finished-run", "History", 500, Some(700))],
                            "next_before":null
                        })
                    }
                }
                "/api/agent/run/cancel" => {
                    assert_eq!(request, json!({"run_id":"same-run"}));
                    json!(null)
                }
                _ => panic!("unexpected dashboard read: {path}"),
            };
            let body = value.to_string();
            stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        }
    });
    (
        Session {
            machine: None,
            connection: HttpConnection::new(&origin, "test-token").unwrap().into(),
            runtime_id,
        },
        server,
    )
}

async fn pair(listing: &mut Listing, local: Session, remote: Result<Session, String>) {
    let (send, mut updates) = tokio::sync::mpsc::channel(4);
    let load = load_sources(
        local,
        Some(vec![("paired".into(), "Remote".into())]),
        |id| {
            assert_eq!(id, "paired");
            std::future::ready(remote.clone())
        },
        (100, 1000),
        Instant::now() + LOAD_TIME,
        None,
        send,
    );
    let apply = async {
        while let Some(update) = updates.recv().await {
            listing.apply(update);
        }
    };
    tokio::join!(load, apply);
}

#[tokio::test]
async fn failed_machine_refresh_keeps_its_rows_while_another_updates() {
    let (local, local_server) = machine("Local", false).await;
    let (remote, remote_server) = machine("Remote", false).await;
    let mut listing = Listing::default();
    pair(&mut listing, local, Ok(remote.clone())).await;
    assert!(listing.history_ready);
    assert_eq!(listing.machines[0].id, LOCAL);
    remote_server.abort();
    assert!(remote_server.await.unwrap_err().is_cancelled());
    let (updated, updated_server) = machine("Updated", false).await;
    pair(&mut listing, updated, Ok(remote)).await;
    let titles: HashMap<_, _> = listing
        .runs
        .iter()
        .map(|row| (row.machine.as_str(), row.record.title.as_str()))
        .collect();
    assert_eq!(
        titles,
        HashMap::from([("local", "Updated chat"), ("paired", "Remote chat")])
    );
    assert_eq!(listing.finished.len(), 2);
    assert!(listing.finished.iter().any(|row| row.machine == "paired"));
    assert_eq!(listing.history.len(), 4);
    assert!(listing.history.iter().any(|row| row.machine == "paired"));
    let mut projects: Vec<_> = listing
        .projects_by_machine
        .values()
        .flatten()
        .map(|project| project.title.as_str())
        .collect();
    projects.sort();
    assert_eq!(projects, ["Remote project", "Updated project"]);
    assert!(!listing.history_ready);
    assert_eq!(listing.machines[0].id, LOCAL);
    assert!(listing.bots.contains_key("paired"));
    assert!(listing.agents.contains_key("paired"));

    let (latest, latest_server) = machine("Latest", false).await;
    let (partial, partial_server) = machine("Partial", true).await;
    pair(&mut listing, latest, Ok(partial)).await;
    assert!(listing.incomplete());
    let remote = listing
        .runs
        .iter()
        .find(|row| row.machine == "paired")
        .unwrap();
    assert_eq!(remote.machine_name, "Remote");
    assert_eq!(remote.record.title, "Partial chat");
    assert!(listing.finished.iter().any(|row| row.machine == "paired"));
    listing.apply(Update::Done(Some(HashSet::from([LOCAL.into()]))));
    assert!(!listing.bots.contains_key("paired"));
    assert!(!listing.agents.contains_key("paired"));
    local_server.abort();
    updated_server.abort();
    latest_server.abort();
    partial_server.abort();
}

#[tokio::test]
async fn rows_keep_their_machine_when_chat_project_and_run_ids_overlap() {
    let (local, local_server) = machine("workshop", false).await;
    let (remote, remote_server) = machine("Research VPS", false).await;
    let (local_read, remote_read) = tokio::join!(
        load_machine(
            local,
            "This computer".into(),
            100,
            1000,
            Instant::now() + LOAD_TIME
        ),
        load_machine(
            remote,
            "Remote".into(),
            100,
            1000,
            Instant::now() + LOAD_TIME
        )
    );
    let mut local = Listing::default();
    let mut remote = Listing::default();
    local.apply(Update::Machine(LOCAL.into(), Some(Box::new(local_read))));
    remote.apply(Update::Machine(
        "paired".into(),
        Some(Box::new(remote_read)),
    ));
    assert_eq!(local.machines[0].name, "workshop");
    assert_eq!(remote.machines[0].name, "Research VPS");
    assert!(!remote.incomplete.contains("paired"));
    assert_eq!(remote.history.len(), 2);
    assert_eq!(remote.history[0].session.runtime_id, "same-installation");
    assert_eq!(local.runs.len(), 1);
    assert_eq!(remote.runs.len(), 1);
    assert_eq!(local.finished.len(), 1);
    assert_eq!(remote.finished.len(), 1);
    assert_eq!(remote.finished[0].record.run_id, "finished-run");
    assert_eq!(remote.finished[0].machine, "paired");
    assert_eq!(remote.finished[0].session.runtime_id, "same-installation");
    assert!(!remote.finished[0].record.status.is_active());
    let local = &local.runs[0];
    let remote = &remote.runs[0];
    assert_eq!(local.record.run_id, remote.record.run_id);
    assert_eq!(local.record.chat_id, remote.record.chat_id);
    assert_eq!(local.machine, "local");
    assert_eq!(remote.machine, "paired");
    assert_eq!(remote.record.title, "Research VPS chat");
    remote
        .session
        .connection
        .cancel_run(&remote.record.run_id)
        .await
        .unwrap();
    local
        .session
        .connection
        .cancel_run(&local.record.run_id)
        .await
        .unwrap();
    remote_server.abort();
    local_server.abort();
}

#[test]
fn usage_keeps_the_last_read_and_ignores_machines_it_never_listed() {
    let session = Session {
        machine: None,
        connection: HttpConnection::new("http://127.0.0.1:9", "test-token")
            .unwrap()
            .into(),
        runtime_id: "local".into(),
    };
    let costs = |observed_at| DailyProviderCosts {
        query: DailyProviderCostQuery {
            from: 0,
            until: 86_400,
            utc_offset_minutes: 0,
        },
        rows: Vec::new(),
        observed_at,
        collection_started_at: None,
        truncated: false,
    };
    let mut listing = Listing::default();
    listing.set_usage("gone", Some(Vec::new()), Some(costs(1)));
    assert!(listing.usage.is_empty());
    listing.sessions.insert(LOCAL.into(), session);
    listing.set_usage(LOCAL, Some(Vec::new()), Some(costs(1)));
    // A failed read of either half keeps what the page showed.
    listing.set_usage(LOCAL, None, None);
    assert_eq!(
        listing.usage[LOCAL]
            .costs
            .as_ref()
            .map(|costs| costs.observed_at),
        Some(1)
    );
    listing.set_usage(LOCAL, None, Some(costs(2)));
    assert_eq!(
        listing.usage[LOCAL]
            .costs
            .as_ref()
            .map(|costs| costs.observed_at),
        Some(2)
    );
    listing.retain_machines(|id| id != LOCAL);
    assert!(listing.usage.is_empty() && listing.sessions.is_empty());
}
