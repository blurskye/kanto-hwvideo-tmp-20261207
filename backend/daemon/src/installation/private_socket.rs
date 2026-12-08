//! The private socket, the only ingress that can act as this computer's own
//! user. Only connections from the daemon's own user are served.
//!
//! On Unix it is a socket file whose peer uid must equal the daemon's uid. The
//! file is already 0600 in a 0700 directory, so this check is defense in depth
//! against root and other accounts. On Windows it is a local named pipe with a
//! random name, an owner-only security descriptor and a check that the client
//! process runs as the daemon's user. Neither can tell the user's terminal from
//! another process of the same user, which is the same trust as the data directory.
use dioxus::server::axum::serve::Listener;
use std::time::Duration;

#[cfg(windows)]
pub(super) use windows::PrivateSocket;

/// Installed in-process ONLY on the private ingress; never grants a principal.
#[derive(Clone)]
pub(super) struct LocalIngress;

#[cfg(unix)]
pub(super) struct PrivateSocket {
    listener: tokio::net::UnixListener,
    owner_uid: u32,
}

#[cfg(unix)]
impl PrivateSocket {
    pub(super) fn new(listener: tokio::net::UnixListener) -> Self {
        Self {
            listener,
            owner_uid: rustix::process::geteuid().as_raw(),
        }
    }
}

#[cfg(unix)]
impl Listener for PrivateSocket {
    type Io = tokio::net::UnixStream;
    type Addr = ();

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            match self.listener.accept().await {
                Ok((stream, _)) => {
                    // A refused peer is dropped without a response or any bytes.
                    let peer = stream.peer_cred().map(|cred| cred.uid());
                    if peer.is_ok_and(|uid| accepts_peer(uid, self.owner_uid)) {
                        return (stream, ());
                    }
                }
                Err(error) => {
                    eprintln!("Private socket accept failed: {error}");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        Ok(())
    }
}

/// Only the daemon's own user is local: never a group, never root.
#[cfg(unix)]
fn accepts_peer(peer_uid: u32, owner_uid: u32) -> bool {
    peer_uid == owner_uid
}

#[cfg(windows)]
mod windows {
    use super::*;
    use kanto_platform::private_file::{pipe_client_is_owner, OwnerOnlySecurity};
    use std::{os::windows::io::AsRawHandle, sync::Arc};
    use tokio::{
        net::windows::named_pipe::{NamedPipeServer, ServerOptions},
        sync::mpsc,
        task::JoinHandle,
    };

    /// Pipe instances kept waiting for a client. A client that finds every
    /// instance busy fails at once instead of waiting, so a few are kept ready
    /// for the CLI, the desktop app and the latency check starting together.
    const WAITING_INSTANCES: usize = 4;

    pub(in crate::installation) struct PrivateSocket {
        name: String,
        connections: mpsc::Receiver<NamedPipeServer>,
        workers: Vec<JoinHandle<()>>,
    }

    impl PrivateSocket {
        /// Create every waiting instance now, so a taken name or a refused
        /// security descriptor fails startup instead of the first client.
        pub(in crate::installation) fn bind(name: String) -> std::io::Result<Self> {
            let security = Arc::new(OwnerOnlySecurity::new()?);
            let (sender, connections) = mpsc::channel(WAITING_INSTANCES);
            let mut instances = Vec::with_capacity(WAITING_INSTANCES);
            for index in 0..WAITING_INSTANCES {
                instances.push(create(&name, &security, index == 0)?);
            }
            let workers = instances
                .into_iter()
                .map(|server| {
                    tokio::spawn(serve_instance(
                        name.clone(),
                        Arc::clone(&security),
                        server,
                        sender.clone(),
                    ))
                })
                .collect();
            Ok(Self {
                name,
                connections,
                workers,
            })
        }

        pub(in crate::installation) fn name(&self) -> &str {
            &self.name
        }
    }

    impl Drop for PrivateSocket {
        fn drop(&mut self) {
            // Closing every waiting instance frees the pipe name.
            for worker in &self.workers {
                worker.abort();
            }
        }
    }

    /// The first instance claims the name: if any process already holds it,
    /// creation fails instead of joining that process's pipe.
    fn create(
        name: &str,
        security: &OwnerOnlySecurity,
        first: bool,
    ) -> std::io::Result<NamedPipeServer> {
        let mut options = ServerOptions::new();
        options
            .first_pipe_instance(first)
            .reject_remote_clients(true);
        // SAFETY: the attributes point into `security`, which outlives this call.
        unsafe { options.create_with_security_attributes_raw(name, security.attributes()) }
    }

    /// Wait for a client, put a fresh instance in its place, then hand the
    /// connection on only when the client runs as the daemon's user.
    async fn serve_instance(
        name: String,
        security: Arc<OwnerOnlySecurity>,
        mut server: NamedPipeServer,
        sender: mpsc::Sender<NamedPipeServer>,
    ) {
        loop {
            let connected = server.connect().await;
            let next = loop {
                match create(&name, &security, false) {
                    Ok(next) => break next,
                    Err(error) => {
                        eprintln!("Private pipe instance failed: {error}");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }
            };
            let accepted = std::mem::replace(&mut server, next);
            match connected {
                // A refused client is disconnected without a response or any bytes.
                Ok(()) => {
                    if matches!(pipe_client_is_owner(accepted.as_raw_handle()), Ok(true))
                        && sender.send(accepted).await.is_err()
                    {
                        return;
                    }
                }
                Err(error) => {
                    eprintln!("Private pipe accept failed: {error}");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }
    }

    impl Listener for PrivateSocket {
        type Io = NamedPipeServer;
        type Addr = ();

        async fn accept(&mut self) -> (Self::Io, Self::Addr) {
            match self.connections.recv().await {
                Some(connection) => (connection, ()),
                // Workers only stop when this listener is dropped.
                None => std::future::pending().await,
            }
        }

        fn local_addr(&self) -> std::io::Result<Self::Addr> {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn only_the_daemon_user_is_local() {
        assert!(accepts_peer(1000, 1000));
        assert!(!accepts_peer(0, 1000), "root is not the owner's local user");
        assert!(
            !accepts_peer(1001, 1000),
            "another account is not the owner's local user"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn serves_a_connection_from_the_daemon_user() {
        struct SocketDir(std::path::PathBuf);
        impl Drop for SocketDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        use std::os::unix::fs::DirBuilderExt;
        let root =
            std::env::temp_dir().join(format!("kanto-private-{:032x}", rand::random::<u128>()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&root)
            .unwrap();
        let root = SocketDir(root);
        let path = root.0.join("socket");
        let mut socket = PrivateSocket::new(tokio::net::UnixListener::bind(&path).unwrap());
        let _client = tokio::net::UnixStream::connect(&path).await.unwrap();
        let accepted = tokio::time::timeout(Duration::from_secs(5), socket.accept()).await;
        assert!(
            accepted.is_ok(),
            "the daemon user's own connection is served"
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn serves_pipe_connections_from_the_daemon_user() {
        let name = kanto_platform::local_pipe::new_name(rand::random());
        let mut socket = PrivateSocket::bind(name.clone()).unwrap();
        assert!(
            PrivateSocket::bind(name.clone()).is_err(),
            "a second daemon cannot take the same pipe name"
        );
        // More clients than waiting instances: each served one is replaced.
        let mut clients = Vec::new();
        for _ in 0..6 {
            clients.push(
                tokio::net::windows::named_pipe::ClientOptions::new()
                    .open(&name)
                    .unwrap(),
            );
            let accepted = tokio::time::timeout(Duration::from_secs(5), socket.accept()).await;
            assert!(
                accepted.is_ok(),
                "the daemon user's own connection is served"
            );
        }
    }
}
