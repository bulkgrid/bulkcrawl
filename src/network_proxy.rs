//! Connection-level guard for local browser and HTTP traffic. DNS is resolved
//! once, all answers are checked, and the connection uses a checked IP address.
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use bulkcrawl_core::{contract::WebCrawlerProxy, network::Policy};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    task::{JoinHandle, JoinSet},
};
use url::Url;

// Chrome can open several connections to one origin at once. Share only
// the lookup in progress, never a socket, a completed answer or a policy
// decision. Each relay owns its own bounded set of concurrent requests.
type Lookup = tokio::sync::OnceCell<Vec<std::net::SocketAddr>>;
#[derive(Default)]
struct Lookups(std::sync::Mutex<std::collections::HashMap<(String, u16), std::sync::Weak<Lookup>>>);

impl Lookups {
    fn pending(&self, host: &str, port: u16) -> Arc<Lookup> {
        let key = (host.to_owned(), port);
        let mut jobs = self.0.lock().unwrap();
        if let Some(job) = jobs.get(&key).and_then(|job| job.upgrade())
            && !job.initialized()
        {
            return job;
        }
        jobs.retain(|_, job| job.strong_count() > 0);
        let job = Arc::new(Lookup::new());
        jobs.insert(key, Arc::downgrade(&job));
        job
    }

    async fn checked(&self, url: &Url, policy: Policy) -> Result<Vec<std::net::SocketAddr>> {
        let host = url.host_str().unwrap_or("").trim_matches(['[', ']']);
        let port = url
            .port_or_known_default()
            .ok_or_else(|| anyhow::anyhow!("Missing port"))?;
        let addresses = if let Ok(ip) = host.parse() {
            vec![std::net::SocketAddr::new(ip, port)]
        } else {
            let job = self.pending(host, port);
            tokio::time::timeout(
                Duration::from_secs(10),
                job.get_or_try_init(|| async {
                    tokio::net::lookup_host((host, port))
                        .await
                        .map(Iterator::collect)
                }),
            )
            .await??
            .clone()
        };
        policy.check_addresses(&addresses)?;
        Ok(addresses)
    }
}

// A single-use socket for the admitted navigation. Keep this on the relay,
// never on a pooled browser. No request or TLS data is sent ahead of Chrome.
#[derive(Clone)]
pub(crate) struct Preconnect {
    policy: Policy,
    lookups: Arc<Lookups>,
    pending: Arc<std::sync::Mutex<Option<Dial>>>,
}

struct Dial {
    origin: url::Origin,
    task: JoinHandle<Result<TcpStream>>,
}

impl Drop for Dial {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Preconnect {
    pub fn prepare(&self, url: &str) {
        let policy = self.policy;
        let Ok(url) = policy.check_url(url) else {
            return;
        };
        if url.scheme() != "https" {
            return;
        }
        let mut slot = self.pending.lock().unwrap();
        if slot.is_none() {
            let lookups = self.lookups.clone();
            *slot = Some(Dial {
                origin: url.origin(),
                task: tokio::spawn(async move {
                    let addresses = lookups.checked(&url, policy).await?;
                    connect_checked(&addresses).await
                }),
            });
        }
    }

    fn take(&self, url: &Url) -> Option<Dial> {
        self.pending
            .lock()
            .unwrap()
            .take_if(|dial| dial.origin == url.origin())
    }
}

async fn connect_checked(endpoints: &[std::net::SocketAddr]) -> Result<TcpStream> {
    // A stalled first route must not use the whole connection budget when
    // the resolver returned alternatives. Only race already checked IPs.
    let connect = async {
        let Some((first, rest)) = endpoints.split_first() else {
            anyhow::bail!("No address for destination");
        };
        if rest.is_empty() {
            return Ok(TcpStream::connect(first).await?);
        }
        let preferred = TcpStream::connect(first);
        tokio::pin!(preferred);
        if let Ok(result) = tokio::time::timeout(Duration::from_millis(200), &mut preferred).await {
            return match result {
                Ok(socket) => Ok(socket),
                Err(_) => Ok(TcpStream::connect(rest).await?),
            };
        }
        // At most two sockets in flight. Drop the other attempt on success.
        let fallback = TcpStream::connect(rest);
        tokio::pin!(fallback);
        tokio::select! {
            result = &mut preferred => match result {
                Ok(socket) => Ok(socket),
                Err(_) => Ok(fallback.await?),
            },
            result = &mut fallback => match result {
                Ok(socket) => Ok(socket),
                Err(_) => Ok(preferred.await?),
            },
        }
    };
    tokio::time::timeout(Duration::from_secs(10), connect).await?
}

pub async fn start(
    proxy: Option<&WebCrawlerProxy>,
    policy: Policy,
) -> Result<(String, JoinHandle<()>, Option<Preconnect>)> {
    if let Some(proxy) = proxy {
        ensure!(
            Url::parse(&proxy.server)?.scheme() == "http",
            "Guarded local crawling currently supports HTTP upstream proxies only"
        );
        Policy::Local.check_url(&proxy.server)?;
    }
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let server = format!("http://{}", listener.local_addr()?);
    let preconnect = proxy.is_none().then(|| Preconnect {
        policy,
        lookups: Default::default(),
        pending: Default::default(),
    });
    let task = serve(listener, proxy.cloned(), policy, preconnect.clone());
    Ok((server, task, preconnect))
}

impl Preconnect {
    // Use this request's policy and single-use dial for a reserved port.
    // The port was bound without listening while the tab was idle.
    pub fn activate(&self, socket: tokio::net::TcpSocket) -> Result<JoinHandle<()>> {
        Ok(serve(
            socket.listen(128)?,
            None,
            self.policy,
            Some(self.clone()),
        ))
    }
}

fn serve(
    listener: TcpListener,
    proxy: Option<WebCrawlerProxy>,
    policy: Policy,
    pending: Option<Preconnect>,
) -> JoinHandle<()> {
    let lookups = pending
        .as_ref()
        .map(|p| p.lookups.clone())
        .unwrap_or_default();
    tokio::spawn(async move {
        let slots = Arc::new(tokio::sync::Semaphore::new(128));
        let mut connections = JoinSet::new();
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    let Ok((mut client, _)) = accepted else { break };
                    let Ok(permit) = slots.clone().try_acquire_owned() else { continue };
                    let proxy = proxy.clone();
                    let pending = pending.clone();
                    let lookups = lookups.clone();
                    connections.spawn(async move {
                        let _permit = permit;
                        let result = tokio::time::timeout(Duration::from_secs(180), relay(&mut client, proxy.as_ref(), policy, pending.as_ref(), &lookups)).await;
                        if !matches!(result, Ok(Ok(()))) {
                            let _ = client.write_all(b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\nContent-Length: 29\r\n\r\nNetwork policy denied request").await;
                        }
                    });
                },
                _ = connections.join_next(), if !connections.is_empty() => {},
            }
        }
    })
}

async fn read_header(client: &mut BufReader<&mut TcpStream>) -> Result<String> {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut bytes = Vec::new();
        while !bytes.ends_with(b"\r\n\r\n") {
            ensure!(bytes.len() < 65_536, "Proxy header exceeds limit");
            let mut limit = (&mut *client).take((65_536 - bytes.len()) as u64);
            ensure!(
                limit.read_until(b'\n', &mut bytes).await? > 0,
                "Incomplete proxy header"
            );
        }
        Ok(String::from_utf8(bytes)?)
    })
    .await?
}

async fn relay(
    client: &mut TcpStream,
    proxy: Option<&WebCrawlerProxy>,
    policy: Policy,
    pending: Option<&Preconnect>,
    lookups: &Lookups,
) -> Result<()> {
    client.set_nodelay(true)?;
    // Retain any buffered payload bytes after the header for the tunnel.
    let mut client = BufReader::new(client);
    let header = read_header(&mut client).await?;
    let mut lines = header.split("\r\n");
    let first = lines.next().unwrap_or("");
    let fields: Vec<_> = first.split_whitespace().collect();
    ensure!(
        fields.len() == 3 && fields[2] == "HTTP/1.1",
        "Invalid proxy request"
    );
    let connect = fields[0] == "CONNECT";
    let url = policy.check_url(&if connect {
        format!("https://{}/", fields[1])
    } else {
        fields[1].into()
    })?;
    ensure!(
        !connect || (url.path() == "/" && url.query().is_none() && url.fragment().is_none()),
        "Invalid CONNECT authority"
    );
    ensure!(
        connect || matches!(url.scheme(), "http" | "ws"),
        "HTTPS requires CONNECT"
    );
    let dial = if connect && proxy.is_none() {
        pending.and_then(|pending| pending.take(&url))
    } else {
        None
    };
    let mut pinned_target = None;
    let mut upstream = if let Some(mut dial) = dial {
        (&mut dial.task).await??
    } else {
        let addresses = lookups.checked(&url, policy).await?;
        if let Some(proxy) = proxy {
            pinned_target = Some(addresses[0]);
            let origin = Policy::Local.check_url(&proxy.server)?;
            let endpoints = lookups.checked(&origin, Policy::Local).await?;
            connect_checked(&endpoints).await?
        } else {
            connect_checked(&addresses).await?
        }
    };
    upstream.set_nodelay(true)?;
    if connect && proxy.is_none() {
        client
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await?;
    } else {
        // A remote proxy must receive a checked IP too; it cannot re-resolve
        // the origin hostname to a private address after our validation.
        let target = if let Some(address) = pinned_target {
            if connect {
                address.to_string()
            } else {
                let mut pinned = url.clone();
                pinned
                    .set_ip_host(address.ip())
                    .map_err(|_| anyhow::anyhow!("Invalid proxy target"))?;
                pinned.to_string()
            }
        } else {
            format!(
                "{}{}",
                url.path(),
                url.query().map(|q| format!("?{q}")).unwrap_or_default()
            )
        };
        let mut forwarded = format!("{} {target} HTTP/1.1\r\n", fields[0]);
        let websocket = lines
            .clone()
            .any(|l| l.eq_ignore_ascii_case("Upgrade: websocket"));
        for line in lines.filter(|s| !s.is_empty()) {
            let (name, _) = line
                .split_once(':')
                .ok_or_else(|| anyhow::anyhow!("Invalid proxy header"))?;
            if ![
                "proxy-authorization",
                "proxy-connection",
                "connection",
                "host",
            ]
            .iter()
            .any(|n| name.eq_ignore_ascii_case(n))
            {
                forwarded.push_str(line);
                forwarded.push_str("\r\n");
            }
        }
        let authority = &url[url::Position::BeforeHost..url::Position::AfterPort];
        forwarded.push_str(&format!("Host: {authority}\r\n"));
        if !connect {
            forwarded.push_str(if websocket {
                "Connection: Upgrade\r\n"
            } else {
                "Connection: close\r\n"
            });
        }
        if let Some(proxy) = proxy.filter(|p| p.username.is_some() || p.password.is_some()) {
            let auth = STANDARD.encode(format!(
                "{}:{}",
                proxy.username.as_deref().unwrap_or(""),
                proxy.password.as_deref().unwrap_or("")
            ));
            forwarded.push_str(&format!("Proxy-Authorization: Basic {auth}\r\n"));
        }
        forwarded.push_str("\r\n");
        upstream.write_all(forwarded.as_bytes()).await?;
    }
    tokio::io::copy_bidirectional_with_sizes(&mut client, &mut upstream, 8192, 32768).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn dns_shares_only_inflight_work_and_rechecks_policy() {
        let lookups = Lookups::default();
        let a = lookups.pending("example.org", 443);
        assert!(Arc::ptr_eq(&a, &lookups.pending("example.org", 443)));
        assert!(!Arc::ptr_eq(&a, &lookups.pending("example.org", 80)));
        assert!(!Arc::ptr_eq(&a, &lookups.pending("other.org", 443)));
        a.set(vec!["127.0.0.1:443".parse().unwrap()]).unwrap();
        assert!(!Arc::ptr_eq(&a, &lookups.pending("example.org", 443)));
        for s in ["https://127.0.0.1/", "http://[::1]/", "http://localhost/"] {
            let url = Url::parse(s).unwrap();
            assert!(lookups.checked(&url, Policy::Local).await.is_ok());
            assert!(lookups.checked(&url, Policy::Public).await.is_err());
        }
    }
    #[tokio::test]
    async fn early_connection_is_silent_and_bound_to_one_origin_and_policy() {
        let target = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = target.local_addr().unwrap();
        let url = format!("https://{addr}/page");
        let (server, task, pending) = start(None, Policy::Local).await.unwrap();
        let pending = pending.unwrap();
        pending.prepare(&url);
        let (mut socket, _) = tokio::time::timeout(Duration::from_secs(2), target.accept())
            .await
            .unwrap()
            .unwrap();
        assert!(
            pending
                .take(&Url::parse("https://example.org").unwrap())
                .is_none()
        );
        assert!(
            pending
                .take(&Url::parse("https://127.0.0.1:1").unwrap())
                .is_none()
        );
        let mut data = [0; 5];
        assert_eq!(
            socket.try_read(&mut data).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        // Close the listening socket so a second dial cannot satisfy this request.
        drop(target);
        let mut client = TcpStream::connect(server.trim_start_matches("http://"))
            .await
            .unwrap();
        // Payload coalesced with the initial headers must reach the tunnel once.
        client
            .write_all(format!("CONNECT {addr} HTTP/1.1\r\nHost: {addr}\r\n\r\nhello").as_bytes())
            .await
            .unwrap();
        assert!(
            read_header(&mut BufReader::new(&mut client))
                .await
                .unwrap()
                .starts_with("HTTP/1.1 200")
        );
        tokio::time::timeout(Duration::from_secs(2), socket.read_exact(&mut data))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&data, b"hello");
        assert!(pending.take(&Url::parse(&url).unwrap()).is_none());
        task.abort();

        let (_, task, pending) = start(None, Policy::Public).await.unwrap();
        let pending = pending.unwrap();
        pending.prepare(&url);
        pending.prepare("http://example.org/");
        assert!(pending.pending.lock().unwrap().is_none());
        task.abort();
    }

    #[tokio::test]
    async fn falls_back_to_a_checked_address_after_refusal() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let valid = listener.local_addr().unwrap();
        let refused = "127.0.0.1:0".parse().unwrap();
        let stream = connect_checked(&[refused, valid]).await.unwrap();
        assert_eq!(stream.peer_addr().unwrap(), valid);
        assert!(connect_checked(&[]).await.is_err());
    }

    #[tokio::test]
    async fn oversized_or_incomplete_header_is_rejected() {
        for data in [
            vec![b'x'; 65_537],
            b"CONNECT example.org:443 HTTP/1.1\r\n".to_vec(),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut socket = TcpStream::connect(listener.local_addr().unwrap())
                .await
                .unwrap();
            let (mut client, _) = listener.accept().await.unwrap();
            let writer = tokio::spawn(async move { socket.write_all(&data).await });
            assert!(read_header(&mut BufReader::new(&mut client)).await.is_err());
            writer.await.unwrap().unwrap();
        }
    }
    #[tokio::test]
    async fn pins_proxy_destinations_and_preserves_auth_and_host() {
        for connect in [false, true] {
            let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let proxy = WebCrawlerProxy {
                server: format!("http://{}", upstream.local_addr().unwrap()),
                username: Some("fixture".into()),
                password: Some("secret".into()),
            };
            let (server, task, pending) = start(Some(&proxy), Policy::Local).await.unwrap();
            assert!(pending.is_none());
            let mut client = TcpStream::connect(server.trim_start_matches("http://"))
                .await
                .unwrap();
            let first = if connect {
                "CONNECT localhost:443"
            } else {
                "GET http://localhost:8080/path?q=1"
            };
            client.write_all(format!("{first} HTTP/1.1\r\nHost: attacker.invalid\r\nProxy-Authorization: attacker\r\n\r\n").as_bytes()).await.unwrap();
            let (mut remote, _) = tokio::time::timeout(Duration::from_secs(5), upstream.accept())
                .await
                .unwrap()
                .unwrap();
            let request = read_header(&mut BufReader::new(&mut remote)).await.unwrap();
            let destination = request.split_whitespace().nth(1).unwrap();
            if connect {
                assert!(destination.parse::<std::net::SocketAddr>().is_ok());
            } else {
                assert!(
                    Url::parse(destination)
                        .unwrap()
                        .host_str()
                        .unwrap()
                        .trim_matches(['[', ']'])
                        .parse::<std::net::IpAddr>()
                        .is_ok()
                );
            }
            assert!(request.contains(if connect {
                "Host: localhost\r\n"
            } else {
                "Host: localhost:8080\r\n"
            }));
            assert!(request.contains(&format!(
                "Proxy-Authorization: Basic {}",
                STANDARD.encode("fixture:secret")
            )));
            assert!(!request.contains("attacker"));
            remote
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                .await
                .unwrap();
            let mut client = BufReader::new(&mut client);
            assert!(
                read_header(&mut client)
                    .await
                    .unwrap()
                    .starts_with("HTTP/1.1 200")
            );
            let mut body = [0; 2];
            client.read_exact(&mut body).await.unwrap();
            assert_eq!(&body, b"ok");
            if connect {
                client.write_all(b"tunnel").await.unwrap();
                let mut echo = [0; 6];
                remote.read_exact(&mut echo).await.unwrap();
                assert_eq!(&echo, b"tunnel");
            }
            task.abort();
        }
    }
    #[tokio::test]
    async fn denies_metadata_and_private_dns_without_contacting_target() {
        let (server, task, _) = start(None, Policy::Public).await.unwrap();
        for target in [
            "localhost",
            "127.0.0.1",
            "169.254.169.254",
            "[::ffff:127.0.0.1]",
        ] {
            let mut socket = TcpStream::connect(server.trim_start_matches("http://"))
                .await
                .unwrap();
            socket
                .write_all(
                    format!("CONNECT {target}:443 HTTP/1.1\r\nHost: {target}\r\n\r\n").as_bytes(),
                )
                .await
                .unwrap();
            assert!(
                read_header(&mut BufReader::new(&mut socket))
                    .await
                    .unwrap()
                    .starts_with("HTTP/1.1 403")
            );
        }
        task.abort();
    }
}

#[tokio::test]
async fn reserved_port_enforces_the_checkout_guard() {
    let target = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.bind(([127, 0, 0, 1], 0).into()).unwrap();
    let address = socket.local_addr().unwrap();
    assert!(TcpStream::connect(address).await.is_err());
    let (_, relay, pending) = start(None, Policy::Public).await.unwrap();
    let listener = pending.unwrap().activate(socket).unwrap();
    let mut client = TcpStream::connect(address).await.unwrap();
    let addr = target.local_addr().unwrap();
    client
        .write_all(format!("CONNECT {addr} HTTP/1.1\r\nHost: {addr}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut response = Vec::new();
    tokio::time::timeout(Duration::from_secs(2), client.read_to_end(&mut response))
        .await
        .unwrap()
        .unwrap();
    assert!(response.starts_with(b"HTTP/1.1 403 "));
    assert!(
        tokio::time::timeout(Duration::from_millis(25), target.accept())
            .await
            .is_err()
    );
    listener.abort();
    relay.abort();
}
