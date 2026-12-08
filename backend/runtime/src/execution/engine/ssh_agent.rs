//! Run-owned, read-only SSH agent. The socket is the only object exposed to a
//! command; private keys are opened from the vault for the current request.
use anyhow::{ensure, Context, Result};
use ssh_agent_lib::proto::{
    Identity, PublicCredential, Request, Response, SignRequest, RSA_SHA2_256, RSA_SHA2_512,
};
use ssh_encoding::{Decode, Encode};
use ssh_key::{Algorithm, HashAlg, PrivateKey, Signature};
use std::{
    future::Future,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    task::{JoinHandle, JoinSet},
};

use crate::{
    credentials::named::NamedSecrets,
    runs::{context::AdmittedRunRequest, coordinator::RunContext},
};

const MAX_MESSAGE: usize = 256 * 1024;
const MAX_CLIENTS: usize = 16;
pub(super) const SOCKET_IN_SANDBOX: &str = "/kanto-ssh-agent.sock";

tokio::task_local! {
    static SOCKET: Option<PathBuf>;
}

pub(crate) fn sandbox_mount() -> Option<PathBuf> {
    SOCKET.try_with(Clone::clone).ok().flatten()
}

/// Physical command custody continues in a different Tokio task. Forward only
/// the socket name, never ownership of the listener or of its directory.
pub(crate) fn for_command<T>(
    socket: Option<PathBuf>,
    work: impl Future<Output = T>,
) -> impl Future<Output = T> {
    // The command owns both pipe readers and the supervisor through cleanup.
    SOCKET.scope(socket, Box::pin(work))
}

pub(crate) async fn scope<T>(
    context: &RunContext<'_>,
    request: &AdmittedRunRequest,
    run: &str,
    work: impl Future<Output = Result<T>>,
) -> Result<T> {
    // Do not inherit a parent's agent, even if this run has no agent of its own.
    if request.connector_delegation.is_some()
        || !super::uses_sandbox_agent(request, &context.data_dir)
    {
        return SOCKET.scope(None, work).await;
    }
    let user = request
        .execution_principal()
        .context("Missing run owner.")?;
    let source = VaultKeys {
        named: NamedSecrets::new(context.database.clone(), context.credentials.clone()),
        user: user.to_owned(),
        bot: request.bot_id().map(str::to_owned),
        project: request.project_directory_id().map(str::to_owned),
        run: run.to_owned(),
    };
    let (directory, listener) = socket(&context.data_dir)?;
    let listener_task = StopOnDrop(tokio::spawn(serve(listener, move |request| {
        let source = source.clone();
        async move { source.respond(request).await }
    })));
    let result = SOCKET
        .scope(Some(directory.path().join("agent")), work)
        .await;
    drop(listener_task);
    drop(directory);
    result
}

fn socket(data_dir: &Path) -> Result<(tempfile::TempDir, UnixListener)> {
    // A private parent prevents socket replacement on the host. The sandbox
    // sees a read-only bind of just the socket inode, not this directory.
    let directory = tempfile::Builder::new()
        .prefix("ssh-")
        .tempdir_in(data_dir.canonicalize()?)?;
    let listener = UnixListener::bind(directory.path().join("agent"))
        .context("Couldn't open this run's SSH agent socket.")?;
    Ok((directory, listener))
}

struct StopOnDrop(JoinHandle<()>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[derive(Clone)]
struct VaultKeys {
    named: NamedSecrets,
    user: String,
    bot: Option<String>,
    project: Option<String>,
    run: String,
}

impl VaultKeys {
    async fn respond(&self, request: Request) -> Result<Response> {
        Box::pin(self.named.with_ssh_keys(
            &self.user,
            self.project.as_deref(),
            self.bot.as_deref(),
            &self.run,
            |keys| handle(request, keys),
        ))
        .await
    }
}

async fn serve<F, Fut>(listener: UnixListener, respond: F)
where
    F: Fn(Request) -> Fut + Clone + Send + 'static,
    Fut: Future<Output = Result<Response>> + Send,
{
    // Dropping the listener task aborts all clients, including clients from a
    // background command whose run ended while it still had the socket open.
    let mut clients = JoinSet::new();
    loop {
        tokio::select! {
            _ = clients.join_next(), if !clients.is_empty() => {}
            stream = listener.accept(), if clients.len() < MAX_CLIENTS => {
                let Ok((stream, _)) = stream else { break };
                let respond = respond.clone();
                clients.spawn(async move {
                    let _ = client(stream, respond).await;
                });
            }
        }
    }
}

async fn client<Fut>(mut stream: UnixStream, respond: impl Fn(Request) -> Fut) -> Result<()>
where
    Fut: Future<Output = Result<Response>>,
{
    loop {
        let bytes =
            tokio::time::timeout(Duration::from_secs(30), read_packet(&mut stream)).await??;
        let mut frame = bytes.as_slice();
        // Reject every mutable operation and unknown extension without decoding
        // or allocating their payloads. Only the two read-only messages exist.
        let response = if matches!(frame.first(), Some(11 | 13)) {
            match Request::decode(&mut frame) {
                Ok(request) if frame.is_empty() => {
                    respond(request).await.unwrap_or(Response::Failure)
                }
                _ => Response::Failure,
            }
        } else {
            Response::Failure
        };
        tokio::time::timeout(
            Duration::from_secs(30),
            write_packet(&mut stream, &response),
        )
        .await??;
    }
}

async fn read_packet(stream: &mut UnixStream) -> Result<Vec<u8>> {
    let size = stream.read_u32().await? as usize;
    ensure!(
        (1..=MAX_MESSAGE).contains(&size),
        "Invalid SSH agent frame size."
    );
    let mut bytes = vec![0; size];
    stream.read_exact(&mut bytes).await?;
    Ok(bytes)
}

async fn write_packet(stream: &mut UnixStream, response: &impl Encode) -> Result<()> {
    let mut bytes = Vec::new();
    response.encode(&mut bytes)?;
    ensure!(
        bytes.len() <= MAX_MESSAGE,
        "SSH agent response is too large."
    );
    stream.write_u32(u32::try_from(bytes.len())?).await?;
    stream.write_all(&bytes).await?;
    Ok(())
}

fn handle<'a>(request: Request, keys: impl IntoIterator<Item = (&'a str, &'a str)>) -> Response {
    let keys = keys.into_iter().filter_map(|(name, value)| {
        let key = parse_key(value)?;
        (!key.is_encrypted()
            && matches!(
                key.algorithm(),
                Algorithm::Ed25519 | Algorithm::Rsa { .. } | Algorithm::Ecdsa { .. }
            ))
        .then_some((name, key))
    });
    match request {
        Request::RequestIdentities => Response::IdentitiesAnswer(
            keys.map(|(name, key)| Identity {
                credential: PublicCredential::Key(key.public_key().key_data().clone()),
                comment: name.to_owned(),
            })
            .collect(),
        ),
        Request::SignRequest(request) => keys
            .filter(|(_, key)| {
                matches!(&request.credential, PublicCredential::Key(public)
                    if public == key.public_key().key_data())
            })
            .find_map(|(_, key)| sign(&key, &request))
            .map_or(Response::Failure, Response::SignResponse),
        _ => Response::Failure,
    }
}

fn parse_key(value: &str) -> Option<PrivateKey> {
    use rsa::{pkcs1::DecodeRsaPrivateKey, pkcs8::DecodePrivateKey};
    if let Ok(key) = PrivateKey::from_openssh(value) {
        return Some(key);
    }
    let key = rsa::RsaPrivateKey::from_pkcs1_pem(value)
        .or_else(|_| rsa::RsaPrivateKey::from_pkcs8_pem(value))
        .ok()?;
    let keypair = ssh_key::private::RsaKeypair::try_from(&key).ok()?;
    PrivateKey::new(ssh_key::private::KeypairData::Rsa(keypair), "").ok()
}

fn sign(key: &PrivateKey, request: &SignRequest) -> Option<Signature> {
    use rsa::{
        rand_core::OsRng,
        signature::{RandomizedSigner, SignatureEncoding, Signer},
    };
    if let ssh_key::private::KeypairData::Rsa(key) = key.key_data() {
        use rsa::traits::PublicKeyParts;
        // ssh-key 0.6.7's conversion passes p twice instead of p and q.
        let key = rsa::RsaPrivateKey::from_components(
            (&key.public.n).try_into().ok()?,
            (&key.public.e).try_into().ok()?,
            (&key.private.d).try_into().ok()?,
            vec![
                (&key.private.p).try_into().ok()?,
                (&key.private.q).try_into().ok()?,
            ],
        )
        .ok()?;
        if key.n().bits() < 2048 {
            return None;
        }
        let (hash, bytes) = match request.flags {
            RSA_SHA2_256 => (
                HashAlg::Sha256,
                rsa::pkcs1v15::SigningKey::<rsa::sha2::Sha256>::new(key)
                    .try_sign_with_rng(&mut OsRng, &request.data)
                    .ok()?
                    .to_vec(),
            ),
            RSA_SHA2_512 => (
                HashAlg::Sha512,
                rsa::pkcs1v15::SigningKey::<rsa::sha2::Sha512>::new(key)
                    .try_sign_with_rng(&mut OsRng, &request.data)
                    .ok()?
                    .to_vec(),
            ),
            _ => return None,
        };
        Signature::new(Algorithm::Rsa { hash: Some(hash) }, bytes).ok()
    } else if request.flags == 0 {
        key.try_sign(&request.data).ok()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsa::{rand_core::OsRng, signature::Verifier};
    use ssh_key::{EcdsaCurve, LineEnding};

    async fn exchange(stream: &mut UnixStream, request: &Request) -> Response {
        let bytes = tokio::time::timeout(Duration::from_secs(5), async {
            write_packet(stream, request).await?;
            read_packet(stream).await
        })
        .await
        .expect("test agent did not respond")
        .unwrap();
        let mut frame = bytes.as_slice();
        let response = Response::decode(&mut frame).unwrap();
        assert!(frame.is_empty());
        response
    }

    fn request(key: &PrivateKey, flags: u32) -> Request {
        Request::SignRequest(SignRequest {
            credential: PublicCredential::Key(key.public_key().key_data().clone()),
            data: b"fixture challenge".to_vec(),
            flags,
        })
    }

    #[tokio::test]
    async fn run_socket_lists_and_signs_only_allowed_keys_and_disappears_after_scope() {
        let data = tempfile::tempdir().unwrap();
        let (dir, listener) = socket(data.path()).unwrap();
        let path = dir.path().join("agent");
        let allowed = PrivateKey::random(&mut OsRng, Algorithm::Ed25519).unwrap();
        let forbidden = PrivateKey::random(&mut OsRng, Algorithm::Ed25519).unwrap();
        let value = std::sync::Arc::new(allowed.to_openssh(LineEnding::LF).unwrap());
        let server = StopOnDrop(tokio::spawn(serve(listener, move |request| {
            let value = value.clone();
            async move { Ok(handle(request, [("ALLOWED", value.as_str())])) }
        })));
        SOCKET
            .scope(Some(path.clone()), async {
                assert_eq!(sandbox_mount().as_deref(), Some(path.as_path()));
                let mut stream = UnixStream::connect(&path).await.unwrap();
                let Response::IdentitiesAnswer(identities) =
                    exchange(&mut stream, &Request::RequestIdentities).await
                else {
                    panic!("expected identities")
                };
                assert_eq!(identities.len(), 1);
                assert_eq!(identities[0].comment, "ALLOWED");
                assert!(
                    matches!(&identities[0].credential, PublicCredential::Key(key)
                if key == allowed.public_key().key_data())
                );
                let Response::SignResponse(signature) =
                    exchange(&mut stream, &request(&allowed, 0)).await
                else {
                    panic!("expected an allowed signature")
                };
                Verifier::verify(allowed.public_key(), b"fixture challenge", &signature).unwrap();
                assert!(matches!(
                    exchange(&mut stream, &request(&forbidden, 0)).await,
                    Response::Failure
                ));
            })
            .await;
        drop(server);
        drop(dir);
        assert!(!path.exists());
        assert!(UnixStream::connect(path).await.is_err());
    }

    #[tokio::test]
    async fn vault_agent_enforces_the_live_bot_grants_and_run_authority() {
        use crate::runs::{
            admission::original_authority::tests::{fixture, intent},
            service,
        };
        use kanto_contracts::{
            bots::{EngineConfig, NewBot, SecretGrant},
            secrets::{
                SaveSecretRequest, SecretDefinition, SecretInput, SecretMetadata, SecretOwner,
            },
        };

        let f = fixture().await;
        let context = f.context();
        let principal = f.caller.principal();
        let allowed = PrivateKey::random(&mut OsRng, Algorithm::Ed25519).unwrap();
        let denied = PrivateKey::random(&mut OsRng, Algorithm::Ed25519).unwrap();
        let named = NamedSecrets::new(context.database.clone(), context.credentials.clone());
        for (id, key) in [("ALLOWED_KEY", &allowed), ("DENIED_KEY", &denied)] {
            let value = key.to_openssh(LineEnding::LF).unwrap();
            named
                .save(
                    principal,
                    SaveSecretRequest {
                        id: id.into(),
                        expected_revision: None,
                        definition: SecretDefinition {
                            name: id.into(),
                            metadata: Some(SecretMetadata::Ssh),
                            owner: SecretOwner::You,
                            consumers: vec![],
                            expires_at: None,
                        },
                        replacement: Some(SecretInput::new(value.as_str().to_owned())),
                    },
                    1,
                )
                .await
                .unwrap();
        }
        let bot = crate::bots::create(
            context.database,
            principal,
            &NewBot {
                name: "Agent fixture".into(),
                engine: EngineConfig::Host,
                secrets: vec![SecretGrant {
                    id: "ALLOWED_KEY".into(),
                }],
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let mut intent = intent();
        intent.bot_id = Some(bot.id);
        let accepted = crate::configuration::chat_budget::queue_saved_chat_fixture(
            &context,
            intent,
            "ssh-agent-fixture",
        )
        .await
        .unwrap();
        let (_, admitted, ..) = service::load_execution(context.database, &accepted.run_id)
            .await
            .unwrap()
            .unwrap();
        let captured = admitted.bot_context.as_ref().unwrap();
        assert_eq!(captured.secrets, ["ALLOWED_KEY"]);
        let source = VaultKeys {
            named,
            user: principal.user_id().to_owned(),
            bot: admitted.bot_id().map(str::to_owned),
            project: admitted.project_directory_id().map(str::to_owned),
            run: accepted.run_id.clone(),
        };
        let pool = context.database.sqlite_pool().unwrap();
        sqlx::query("update agent_runs set lifecycle_status='running' where id=$1")
            .bind(&accepted.run_id)
            .execute(pool)
            .await
            .unwrap();
        let Response::IdentitiesAnswer(identities) =
            source.respond(Request::RequestIdentities).await.unwrap()
        else {
            panic!("expected vault-backed identities")
        };
        assert_eq!(identities.len(), 1);
        assert_eq!(identities[0].comment, "ALLOWED_KEY");
        let Response::SignResponse(signature) = source.respond(request(&allowed, 0)).await.unwrap()
        else {
            panic!("expected signature from the vault key")
        };
        Verifier::verify(allowed.public_key(), b"fixture challenge", &signature).unwrap();
        assert!(matches!(
            source.respond(request(&denied, 0)).await.unwrap(),
            Response::Failure
        ));
        sqlx::query("update agent_runs set lifecycle_status='cancelled' where id=$1")
            .bind(&accepted.run_id)
            .execute(pool)
            .await
            .unwrap();
        assert!(source.respond(Request::RequestIdentities).await.is_err());
        f.close().await;
    }

    #[test]
    fn agent_signs_ecdsa_and_both_rsa_sha2_algorithms_but_not_rsa_sha1() {
        let ecdsa = Algorithm::Ecdsa {
            curve: EcdsaCurve::NistP256,
        };
        let ecdsa_key = PrivateKey::random(&mut OsRng, ecdsa).unwrap();
        // A fixed, test-only RSA key avoids slow prime generation in debug builds.
        let rsa_key =
            PrivateKey::from_openssh(include_str!("fixtures/ssh_agent_rsa_test_key")).unwrap();
        for (key, flags) in [
            (ecdsa_key, &[0][..]),
            (rsa_key, &[RSA_SHA2_256, RSA_SHA2_512][..]),
        ] {
            let algorithm = key.algorithm();
            let value = key.to_openssh(LineEnding::LF).unwrap();
            for &flag in flags {
                let Response::SignResponse(signature) =
                    handle(request(&key, flag), [("ALLOWED", value.as_str())])
                else {
                    panic!("expected a signature for {algorithm:?}, flag {flag}")
                };
                match flag {
                    RSA_SHA2_256 => assert_eq!(
                        signature.algorithm(),
                        Algorithm::Rsa {
                            hash: Some(HashAlg::Sha256)
                        }
                    ),
                    RSA_SHA2_512 => assert_eq!(
                        signature.algorithm(),
                        Algorithm::Rsa {
                            hash: Some(HashAlg::Sha512)
                        }
                    ),
                    _ => assert_eq!(signature.algorithm(), algorithm),
                }
                Verifier::verify(key.public_key(), b"fixture challenge", &signature).unwrap();
            }
            if matches!(algorithm, Algorithm::Rsa { .. }) {
                assert!(matches!(
                    handle(request(&key, 0), [("ALLOWED", value.as_str())]),
                    Response::Failure
                ));
            }
        }
    }
}
