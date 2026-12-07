use std::io;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{
    atomic::{AtomicU32, Ordering},
    Arc,
};
use std::time::Duration;

use base64::Engine;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpStream, UnixListener, UnixStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::{JoinHandle, JoinSet};
use tokio_rustls::rustls::{
    pki_types::{pem::PemObject, CertificateDer, ServerName},
    ClientConfig, RootCertStore,
};

use super::config::{Proxy, ProxyScheme};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(12);
const MAX_HANDSHAKES: usize = 64;
const MAX_CONNECTIONS: usize = 8192;
const FD_RESERVE: u64 = 128;

fn connection_limit() -> usize {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
        return 1024;
    }
    // Each active stream pair consumes two descriptors. Leave headroom for the daemon.
    let capacity = limit.rlim_cur.saturating_sub(FD_RESERVE) / 2;
    usize::try_from(capacity)
        .unwrap_or(usize::MAX)
        .clamp(1, MAX_CONNECTIONS)
}

pub(super) struct Relay {
    task: JoinHandle<()>,
    browser: Arc<AtomicU32>,
}

impl Relay {
    pub(super) fn start(path: &Path, proxy: Proxy, pin: Option<SocketAddr>) -> io::Result<Self> {
        let listener = UnixListener::bind(path)?;
        let browser = Arc::new(AtomicU32::new(0));
        let browser_for_task = Arc::clone(&browser);
        let tls = if proxy.scheme == ProxyScheme::Https {
            let mut roots =
                RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            if let Some(path) = std::env::var_os("AGENTFOX_PROXY_CA_FILE") {
                let error =
                    |_| io::Error::new(io::ErrorKind::InvalidData, "invalid additional proxy CA");
                roots
                    .add(CertificateDer::from_pem_file(path).map_err(error)?)
                    .map_err(|_| {
                        io::Error::new(io::ErrorKind::InvalidData, "invalid additional proxy CA")
                    })?;
            }
            let config = ClientConfig::builder()
                .with_root_certificates(roots)
                .with_no_client_auth();
            Some(tokio_rustls::TlsConnector::from(Arc::new(config)))
        } else {
            None
        };
        let proxy = Arc::new(proxy);
        let task = tokio::spawn(async move {
            let mut connections = JoinSet::new();
            let handshakes = Arc::new(Semaphore::new(MAX_HANDSHAKES));
            let capacity = connection_limit();
            loop {
                tokio::select! {
                    _ = connections.join_next(), if !connections.is_empty() => {},
                    next = async {
                        let permit = Arc::clone(&handshakes).acquire_owned().await.expect("relay semaphore is open");
                        listener.accept().await.map(|(stream, _)| (stream, permit))
                    }, if connections.len() < capacity => {
                        let (stream, permit) = match next {
                            Ok(result) => result,
                            Err(_) => {
                                // EMFILE and other accept failures are not a permanent tunnel outage.
                                tokio::time::sleep(Duration::from_millis(50)).await;
                                continue;
                            }
                        };
                        let browser = Arc::clone(&browser_for_task);
                        let proxy = Arc::clone(&proxy);
                        let tls = tls.clone();
                        connections.spawn(async move {
                            let root = browser.load(Ordering::Acquire);
                            if stream.peer_cred().is_ok_and(|cred| {
                                cred.uid() == unsafe { libc::geteuid() }
                                    && cred.pid().is_some_and(|pid| browser_tree(pid as u32, root))
                            }) {
                                let _ = serve(stream, &proxy, tls.as_ref(), pin, permit).await;
                            }
                        });
                    }
                }
            }
        });
        Ok(Self { task, browser })
    }

    pub(super) fn allow_browser(&self, pid: u32) {
        self.browser.store(pid, Ordering::Release);
    }

    pub(super) fn alive(&self) -> bool {
        !self.task.is_finished()
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.task.abort(); // dropping JoinSet aborts all active CONNECTs as well
    }
}

fn browser_tree(mut pid: u32, root: u32) -> bool {
    if root == 0 {
        return false;
    }
    for _ in 0..64 {
        if pid == root {
            return true;
        }
        if pid <= 1 {
            break;
        }
        let Ok(status) = std::fs::read_to_string(format!("/proc/{pid}/status")) else {
            break;
        };
        let Some(parent) = status
            .lines()
            .find_map(|line| line.strip_prefix("PPid:")?.trim().parse::<u32>().ok())
        else {
            break;
        };
        pid = parent;
    }
    false
}

trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

struct Target {
    /// Complete RFC1928 address (address type, address, port).
    address: Vec<u8>,
    authority: String,
}

fn bad_protocol() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid proxy handshake")
}

async fn target(stream: &mut UnixStream) -> io::Result<Target> {
    let mut greeting = [0; 2];
    stream.read_exact(&mut greeting).await?;
    if greeting[0] != 5 {
        return Err(bad_protocol());
    }
    let mut methods = vec![0; usize::from(greeting[1])];
    stream.read_exact(&mut methods).await?;
    if !methods.contains(&0) {
        stream.write_all(&[5, 255]).await?;
        return Err(bad_protocol());
    }
    stream.write_all(&[5, 0]).await?;
    let mut header = [0; 4];
    stream.read_exact(&mut header).await?;
    if header[..3] != [5, 1, 0] {
        return Err(bad_protocol()); // only CONNECT; never UDP ASSOCIATE or BIND
    }
    let mut address = vec![header[3]];
    let host = match header[3] {
        1 => {
            let mut bytes = [0; 4];
            stream.read_exact(&mut bytes).await?;
            address.extend(bytes);
            std::net::Ipv4Addr::from(bytes).to_string()
        }
        4 => {
            let mut bytes = [0; 16];
            stream.read_exact(&mut bytes).await?;
            address.extend(bytes);
            format!("[{}]", std::net::Ipv6Addr::from(bytes))
        }
        3 => {
            let len = stream.read_u8().await?;
            let mut bytes = vec![0; usize::from(len)];
            stream.read_exact(&mut bytes).await?;
            if bytes.is_empty()
                || !bytes
                    .iter()
                    .all(|c| c.is_ascii_alphanumeric() || b".-_".contains(c))
            {
                return Err(bad_protocol());
            }
            address.push(len);
            address.extend(&bytes);
            String::from_utf8(bytes).map_err(|_| bad_protocol())?
        }
        _ => return Err(bad_protocol()),
    };
    let port = stream.read_u16().await?;
    if port == 0 {
        return Err(bad_protocol());
    }
    address.extend(port.to_be_bytes());
    Ok(Target {
        address,
        authority: format!("{host}:{port}"),
    })
}

async fn serve(
    mut client: UnixStream,
    proxy: &Proxy,
    tls: Option<&tokio_rustls::TlsConnector>,
    pin: Option<SocketAddr>,
    handshake: OwnedSemaphorePermit,
) -> io::Result<()> {
    let result = tokio::time::timeout(CONNECT_TIMEOUT, async {
        let target = target(&mut client).await?;
        connect(proxy, tls, &target, pin).await
    })
    .await;
    drop(handshake);
    let mut upstream = match result {
        Ok(Ok(upstream)) => upstream,
        _ => {
            let _ = client.write_all(&[5, 1, 0, 1, 0, 0, 0, 0, 0, 0]).await;
            return Err(bad_protocol());
        }
    };
    client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
    tokio::io::copy_bidirectional(&mut client, &mut upstream).await?;
    Ok(())
}

async fn connect(
    proxy: &Proxy,
    tls: Option<&tokio_rustls::TlsConnector>,
    target: &Target,
    pin: Option<SocketAddr>,
) -> io::Result<Box<dyn Stream>> {
    // Remote endpoints were resolved and validated before starting the relay.
    // TLS still authenticates the original hostname, not the selected address.
    let tcp = if let Some(address) = pin {
        TcpStream::connect(address).await?
    } else {
        TcpStream::connect((proxy.host.as_str(), proxy.port)).await?
    };
    let mut stream: Box<dyn Stream> = if let Some(tls) = tls {
        let name = ServerName::try_from(proxy.host.clone()).map_err(|_| bad_protocol())?;
        Box::new(tls.connect(name, tcp).await?)
    } else {
        Box::new(tcp)
    };
    match proxy.scheme {
        ProxyScheme::Socks => socks_connect(&mut stream, proxy, target).await?,
        ProxyScheme::Http | ProxyScheme::Https => http_connect(&mut stream, proxy, target).await?,
    }
    Ok(stream)
}

async fn socks_connect(
    stream: &mut Box<dyn Stream>,
    proxy: &Proxy,
    target: &Target,
) -> io::Result<()> {
    let method = if proxy.auth.is_some() { 2 } else { 0 };
    stream.write_all(&[5, 1, method]).await?;
    let mut reply = [0; 2];
    stream.read_exact(&mut reply).await?;
    if reply != [5, method] {
        return Err(bad_protocol()); // never downgrade authenticated upstreams
    }
    if let Some((user, pass)) = &proxy.auth {
        let mut request = vec![1, user.len() as u8];
        request.extend(user);
        request.push(pass.len() as u8);
        request.extend(pass);
        stream.write_all(&request).await?;
        stream.read_exact(&mut reply).await?;
        if reply != [1, 0] {
            return Err(bad_protocol());
        }
    }
    let mut request = vec![5, 1, 0];
    request.extend(&target.address);
    stream.write_all(&request).await?;
    let mut header = [0; 4];
    stream.read_exact(&mut header).await?;
    if header[..3] != [5, 0, 0] {
        return Err(bad_protocol());
    }
    let len = match header[3] {
        1 => 4,
        4 => 16,
        3 => usize::from(stream.read_u8().await?),
        _ => return Err(bad_protocol()),
    };
    let mut address = vec![0; len + 2];
    stream.read_exact(&mut address).await?;
    Ok(())
}

async fn http_connect(
    stream: &mut Box<dyn Stream>,
    proxy: &Proxy,
    target: &Target,
) -> io::Result<()> {
    let addr = &target.authority;
    let mut request = format!("CONNECT {addr} HTTP/1.1\r\nHost: {addr}\r\n");
    if let Some((user, pass)) = &proxy.auth {
        let credentials = [user.as_slice(), b":", pass.as_slice()].concat();
        let encoded = base64::engine::general_purpose::STANDARD.encode(&credentials);
        request.push_str(&format!("Proxy-Authorization: Basic {encoded}\r\n"));
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).await?;
    let mut head = Vec::new();
    // Do not consume tunneled bytes after the response header.
    while head.len() < 16 * 1024 {
        head.push(stream.read_u8().await?);
        if head.ends_with(b"\r\n\r\n") {
            let mut fields = head.split(|c| *c == b' ');
            if matches!(fields.next(), Some(b"HTTP/1.0" | b"HTTP/1.1"))
                && fields.next().is_some_and(|status| {
                    status.starts_with(b"2")
                        && status.len() == 3
                        && status[1..].iter().all(u8::is_ascii_digit)
                })
            {
                return Ok(());
            }
            break;
        }
    }
    Err(bad_protocol())
}

#[cfg(test)]
mod tests {
    use super::super::config::{Config, Mode};
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn http_connect_auth_and_remote_dns() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let cfg = Config::default()
            .overridden(
                &json!({"proxy":format!("http://u:p@{}", listener.local_addr().unwrap())}),
                true,
            )
            .unwrap();
        let Mode::Proxy(proxy) = cfg.mode else {
            panic!("expected proxy")
        };
        let upstream = tokio::spawn(async move {
            let (mut tcp, _) = listener.accept().await.unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                head.push(tcp.read_u8().await.unwrap());
            }
            assert_eq!(head, b"CONNECT dns-is-remote.invalid:443 HTTP/1.1\r\nHost: dns-is-remote.invalid:443\r\nProxy-Authorization: Basic dTpw\r\n\r\n");
            tcp.write_all(b"HTTP/1.1 200 OK\r\n\r\nabc").await.unwrap();
        });
        let target = Target {
            address: vec![],
            authority: "dns-is-remote.invalid:443".into(),
        };
        let mut stream = connect(&proxy, None, &target, None).await.unwrap();
        let mut bytes = [0; 3];
        stream.read_exact(&mut bytes).await.unwrap();
        assert_eq!(&bytes, b"abc");
        upstream.await.unwrap();
    }

    #[tokio::test]
    async fn socks_rfc1929_auth_and_hostname() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let cfg = Config::default()
            .overridden(
                &json!({"proxy":format!("socks5://u:p@{}", listener.local_addr().unwrap())}),
                true,
            )
            .unwrap();
        let Mode::Proxy(proxy) = cfg.mode else {
            panic!("expected proxy")
        };
        let upstream = tokio::spawn(async move {
            let (mut tcp, _) = listener.accept().await.unwrap();
            let mut greeting = [0; 3];
            tcp.read_exact(&mut greeting).await.unwrap();
            assert_eq!(greeting, [5, 1, 2]);
            tcp.write_all(&[5, 2]).await.unwrap();
            let mut auth = [0; 5];
            tcp.read_exact(&mut auth).await.unwrap();
            assert_eq!(&auth, b"\x01\x01u\x01p");
            tcp.write_all(&[1, 0]).await.unwrap();
            let mut address = [0; 12];
            tcp.read_exact(&mut address).await.unwrap();
            assert_eq!(&address, b"\x05\x01\0\x03\x05a.b.c\x01\xbb");
            tcp.write_all(b"\x05\0\0\x01\0\0\0\0\0\0").await.unwrap();
        });
        let target = Target {
            address: b"\x03\x05a.b.c\x01\xbb".to_vec(),
            authority: "a.b.c:443".into(),
        };
        connect(&proxy, None, &target, None).await.unwrap();
        upstream.await.unwrap();
    }
}
