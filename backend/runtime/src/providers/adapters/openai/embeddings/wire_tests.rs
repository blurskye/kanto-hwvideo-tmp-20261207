//! Owned HTTP peer exercises the actual authentication, bounded request/response
//! path and decoder. No paid provider, stored user account or tokenizer stub.
use super::*;
use crate::{configuration::network::{HttpDispatchEffect,HttpDispatchGuard,NetworkSettings},
    providers::{data::AdapterClient,operations::media::RefreshLocks},storage::db::Database};
use std::{future::Future,pin::Pin,sync::{Arc,atomic::{AtomicUsize,Ordering}},time::Duration};
use tokio::io::{AsyncReadExt,AsyncWriteExt};

struct Gate(AtomicUsize);
impl HttpDispatchGuard for Gate {
    fn authorize(&self)->Pin<Box<dyn Future<Output=anyhow::Result<()>>+Send+'_>> {
        Box::pin(async move {self.0.fetch_add(1,Ordering::SeqCst);Ok(())})
    }
    fn authorize_effect(&self,effect:HttpDispatchEffect)->Pin<Box<dyn Future<Output=anyhow::Result<()>>+Send+'_>> {
        Box::pin(async move {if effect!=HttpDispatchEffect::Current {self.0.fetch_add(1,Ordering::SeqCst);}Ok(())})
    }
}

#[tokio::test]
async fn actual_post_preserves_inputs_dimensions_usage_and_never_replays_lost_response() {
    let db=Database::connect("sqlite::memory:").await.unwrap();
    crate::storage::db::migrations::canonical::migrate(&db).await.unwrap();
    crate::storage::db::queries::identity::create_initial_admin(&db,"owner","owner","unused fixture PHC",1).await.unwrap();
    let root=std::env::temp_dir().join(format!("kanto-embedding-wire-{}",uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let store = crate::storage::installed::DurableStore::from_test_database(
        db.clone(),
        root.clone(),
    );
    let resources = crate::resources::RuntimeResources::from_store(store, &root).unwrap();
    let caller = crate::identity::caller::test_support::caller(&resources, "owner")
        .await
        .unwrap();
    let custody = resources.credentials.clone();
    let now=crate::providers::usage_reporting::now();
    let network=NetworkSettings::new(db.clone(),custody);
    network
        .save(
            &caller,
            kanto_contracts::network_settings::SaveNetworkSettingsRequest {
                expected_revision: 0,
                configuration: kanto_contracts::network_settings::NetworkConfiguration {
                    default_egress: kanto_contracts::network_settings::EgressBinding::Direct,
                    ..Default::default()
                },
            },
        )
        .await
        .unwrap();
    let capture=network.http_client("owner",None,&Default::default(),now).await.unwrap();
    let gate=Arc::new(Gate(AtomicUsize::new(0)));
    let client=AdapterClient::from_captured(capture,db,&super::super::ADAPTER).with_dispatch_guard(gate.clone());
    let mut models=crate::providers::discovery::parse_openai_catalog(&json!({"data":[{"id":"text-embedding-3-small"}]}),"https://api.openai.com/v1/chat/completions",kanto_contracts::providers::catalog::ModelProtocol::OpenAiCompatible).unwrap();
    let model=&mut models[0]; model.operations=super::super::model_operations(model);
    let texts=vec!["  日本語\r\n🙂  ".to_owned(),"exact second input".to_owned()];
    for lost in [false,true] {
        let listener=tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint=format!("http://{}/v1/embeddings",listener.local_addr().unwrap());
        let peer=tokio::spawn(async move {
            let (mut socket,_)=tokio::time::timeout(Duration::from_secs(5),listener.accept()).await.unwrap().unwrap();
            let mut bytes=Vec::new();
            loop {
                let mut part=[0;4096];
                let count=tokio::time::timeout(Duration::from_secs(5),socket.read(&mut part)).await.unwrap().unwrap();
                assert!(count>0 && bytes.len()+count<=65536);bytes.extend_from_slice(&part[..count]);
                if let Some(end)=bytes.windows(4).position(|v|v==b"\r\n\r\n") {
                    let head=String::from_utf8_lossy(&bytes[..end]).to_ascii_lowercase();
                    let length=head.lines().find_map(|s|s.strip_prefix("content-length:")).unwrap().trim().parse::<usize>().unwrap();
                    if bytes.len()>=end+4+length {break;}
                }
            }
            if !lost {
                let body=json!({"object":"list","model":"text-embedding-3-small","data":[
                    {"object":"embedding","index":1,"embedding":[0.0,1.0]},
                    {"object":"embedding","index":0,"embedding":[1.0,0.0]}],
                    "usage":{"prompt_tokens":12,"total_tokens":12}}).to_string();
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            }
            drop(socket);
            assert!(tokio::time::timeout(Duration::from_millis(150),listener.accept()).await.is_err(),"No request replay is authorized.");
            String::from_utf8(bytes).unwrap()
        });
        let locks=RefreshLocks::default();
        let call=MediaCall {client:&client,model,credential:"owned-fixture-key",locks:&locks};
        let input = preflight(&model.id, &texts, 2).unwrap();
        let result = send(&super::super::ADAPTER, call, input, &endpoint).await;
        if lost {assert!(matches!(result,Err(Failure::Unknown)));}
        else {let output=result.unwrap();assert_eq!(output.vectors,vec![vec![1.0,0.0],vec![0.0,1.0]]);assert_eq!(output.total_tokens,12);}
        let request=peer.await.unwrap();
        let (headers,body)=request.split_once("\r\n\r\n").unwrap();
        assert!(headers.starts_with("POST /v1/embeddings HTTP/1.1"));
        assert!(headers.to_ascii_lowercase().contains("authorization: bearer owned-fixture-key"));
        let body:serde_json::Value=serde_json::from_str(body).unwrap();
        assert_eq!(body["input"],json!(texts));assert_eq!(body["dimensions"],2);
        assert_eq!(body["encoding_format"],"float");assert_eq!(body["model"],"text-embedding-3-small");
    }
    assert_eq!(gate.0.load(Ordering::SeqCst),2);
    drop(client);std::fs::remove_dir_all(root).unwrap();
}
