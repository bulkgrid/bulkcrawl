//! Browser proxy configuration. Authenticated HTTP proxies use a loopback relay
//! so credentials are sent only to the proxy, never to an origin auth challenge.
use anyhow::{Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use bulkcrawl_core::contract::WebCrawlerProxy;
use chromiumoxide::cdp::browser_protocol::target::CreateBrowserContextParams;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::{JoinHandle, JoinSet},
};
use url::Url;

pub fn validate(proxy: Option<&WebCrawlerProxy>) -> Result<()> {
    if let Some(proxy) = proxy {
        let url =
            Url::parse(&proxy.server).map_err(|_| anyhow::anyhow!("Invalid proxy server URL"))?;
        ensure!(
            matches!(url.scheme(), "http" | "https" | "socks5"),
            "Unsupported proxy protocol"
        );
        ensure!(
            url.host_str().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && matches!(url.path(), "" | "/"),
            "Proxy server must be an origin; supply credentials in username/password"
        );
        if proxy.username.is_some() || proxy.password.is_some() {
            ensure!(
                url.scheme() == "http",
                "Authenticated proxies currently require HTTP transport"
            );
            ensure!(
                !proxy.username.as_deref().unwrap_or("").contains(':'),
                "Proxy username cannot contain a colon"
            );
        }
    }
    Ok(())
}

pub struct BrowserProxy {
    pub preconnect: Option<crate::network_proxy::Preconnect>,
    server: Option<String>,
    task: Option<JoinHandle<()>>,
}
impl BrowserProxy {
    pub async fn guarded(
        proxy: Option<&WebCrawlerProxy>,
        policy: Option<bulkcrawl_core::network::Policy>,
    ) -> Result<Self> {
        if let Some(policy) = policy {
            validate(proxy)?;
            let (server, task, preconnect) = crate::network_proxy::start(proxy, policy).await?;
            Ok(Self {
                preconnect,
                server: Some(server),
                task: Some(task),
            })
        } else {
            Self::start(proxy).await
        }
    }
    pub fn activate_reserved(&self, socket: Option<tokio::net::TcpSocket>) -> Result<Option<Self>> {
        match (socket, &self.preconnect) {
            (Some(socket), Some(direct)) => Ok(Some(Self {
                task: Some(direct.activate(socket)?),
                preconnect: None,
                server: None,
            })),
            (None, None) if self.server.is_none() => Ok(None),
            _ => bail!("Reserved context does not match the direct transport"),
        }
    }

    pub fn transport(
        &self,
        policy: Option<bulkcrawl_core::network::Policy>,
    ) -> Option<WebCrawlerProxy> {
        policy.and_then(|_| {
            self.server.as_ref().map(|server| WebCrawlerProxy {
                server: server.clone(),
                username: None,
                password: None,
            })
        })
    }
    pub async fn start(proxy: Option<&WebCrawlerProxy>) -> Result<Self> {
        validate(proxy)?;
        let Some(proxy) = proxy else {
            return Ok(Self {
                preconnect: None,
                server: None,
                task: None,
            });
        };
        if proxy.username.is_none() && proxy.password.is_none() {
            return Ok(Self {
                preconnect: None,
                server: Some(proxy.server.clone()),
                task: None,
            });
        }
        let url = Url::parse(&proxy.server)?;
        let host = url.host_str().unwrap().trim_matches(['[', ']']).to_owned();
        let port = url.port_or_known_default().unwrap();
        let authorization = STANDARD.encode(format!(
            "{}:{}",
            proxy.username.as_deref().unwrap_or(""),
            proxy.password.as_deref().unwrap_or("")
        ));
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let server = format!("http://{}", listener.local_addr()?);
        let task = tokio::spawn(async move {
            let mut connections = JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((mut client,_)) = accepted else { break; };
                        let host = host.clone(); let authorization = authorization.clone();
                        connections.spawn(async move {
                            if relay(&mut client,&host,port,&authorization).await.is_err() {
                                let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").await;
                            }
                        });
                    }
                    _ = connections.join_next(), if !connections.is_empty() => {}
                }
            }
        });
        Ok(Self {
            preconnect: None,
            server: Some(server),
            task: Some(task),
        })
    }
    pub fn context(&self) -> CreateBrowserContextParams {
        CreateBrowserContextParams {
            proxy_server: self.server.clone(),
            // Explicit proxy means even loopback targets go through it, matching Playwright.
            proxy_bypass_list: self.server.as_ref().map(|_| "<-loopback>".into()),
            ..Default::default()
        }
    }
}
impl Drop for BrowserProxy {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}
async fn relay(client: &mut TcpStream, host: &str, port: u16, authorization: &str) -> Result<()> {
    let mut header = Vec::new();
    while !header.ends_with(b"\r\n\r\n") {
        if header.len() >= 65536 {
            bail!("Proxy request header too large");
        }
        header.push(client.read_u8().await?);
    }
    let header = std::str::from_utf8(&header)?;
    let mut lines = header.split("\r\n");
    let first = lines.next().unwrap_or("");
    let mut forwarded = format!("{first}\r\n");
    for line in lines.filter(|s| !s.is_empty()) {
        let name = line.split(':').next().unwrap_or("");
        if !name.eq_ignore_ascii_case("proxy-authorization")
            && !name.eq_ignore_ascii_case("proxy-connection")
            && !name.eq_ignore_ascii_case("connection")
        {
            forwarded.push_str(line);
            forwarded.push_str("\r\n");
        }
    }
    if !first.starts_with("CONNECT ") {
        forwarded.push_str("Connection: close\r\n");
    }
    forwarded.push_str(&format!(
        "Proxy-Authorization: Basic {authorization}\r\n\r\n"
    ));
    let mut upstream = TcpStream::connect((host, port)).await?;
    upstream.write_all(forwarded.as_bytes()).await?;
    // Chromium opens a fresh tunnel/connection as needed. Force HTTP forward
    // requests closed so subsequent requests cannot skip authorization injection.
    tokio::io::copy_bidirectional(client, &mut upstream).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::{Duration, timeout};
    async fn header(stream: &mut TcpStream) -> String {
        let mut bytes = Vec::new();
        while !bytes.ends_with(b"\r\n\r\n") {
            bytes.push(stream.read_u8().await.unwrap());
        }
        String::from_utf8(bytes).unwrap()
    }
    #[tokio::test]
    async fn authenticates_forward_requests_and_connect_tunnels() {
        timeout(Duration::from_secs(5), async {
            for method in ["GET http://origin.invalid/page HTTP/1.1", "CONNECT origin.invalid:443 HTTP/1.1"] {
                let upstream=TcpListener::bind("127.0.0.1:0").await.unwrap();
                let proxy=WebCrawlerProxy{server:format!("http://{}",upstream.local_addr().unwrap()),username:Some("user".into()),password:Some("secret".into())};
                let bridge=BrowserProxy::start(Some(&proxy)).await.unwrap();
                let address=bridge.server.as_ref().unwrap().strip_prefix("http://").unwrap();
                let mut client=TcpStream::connect(address).await.unwrap();
                client.write_all(format!("{method}\r\nHost: origin.invalid\r\nProxy-Authorization: attacker\r\nConnection: keep-alive\r\n\r\n").as_bytes()).await.unwrap();
                let (mut remote,_)=upstream.accept().await.unwrap();
                let request=header(&mut remote).await;
                assert!(request.starts_with(method));
                assert!(request.contains("Proxy-Authorization: Basic dXNlcjpzZWNyZXQ=\r\n"));
                assert!(!request.contains("attacker"));
                if method.starts_with("GET") {assert!(request.contains("Connection: close"));}
                remote.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok").await.unwrap();
                assert!(header(&mut client).await.starts_with("HTTP/1.1 200"));
                let mut body=[0;2];client.read_exact(&mut body).await.unwrap();assert_eq!(&body,b"ok");
                if method.starts_with("CONNECT") {
                    client.write_all(b"tunnel").await.unwrap();let mut bytes=[0;6];remote.read_exact(&mut bytes).await.unwrap();assert_eq!(&bytes,b"tunnel");
                }
                drop(bridge);
            }
        }).await.unwrap();
    }
    #[test]
    fn rejects_credential_urls_and_unsupported_authenticated_transport() {
        for server in [
            "http://user:secret@proxy.invalid",
            "file:///tmp/proxy",
            "https://proxy.invalid",
        ] {
            assert!(
                validate(Some(&WebCrawlerProxy {
                    server: server.into(),
                    username: Some("user".into()),
                    password: None
                }))
                .is_err()
            );
        }
    }
}
