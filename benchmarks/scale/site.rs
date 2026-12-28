//! Shared loopback workload, timer and result checks for both Rust libraries.
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Instant;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

struct Site {
    headers: Vec<String>,
    article: String,
    served: Vec<AtomicUsize>,
    connections: AtomicUsize,
}

fn path(i: usize) -> String {
    if i == 0 {
        "/".into()
    } else {
        format!("/p/{i}")
    }
}

impl Site {
    fn new(total: usize) -> Self {
        let article =
            "<p>A trail map shows distances between shelters, water stops and trail junctions.</p>"
                .repeat(42)
                + "<p>End of field guide.</p></article></body></html>";
        let headers = (0..total).map(|id| {
            let first = id * 24 + 1;
            let links = (first..total.min(first + 24))
                .chain(std::iter::once((id * 7 + 3) % total))
                .map(|child| format!("<a href=\"{}\">Map {child}</a> ", path(child)))
                .collect::<String>();
            let prefix = format!("<!doctype html><html><head><title>Map {id}</title></head><body><nav>{links}</nav><article><h1>Field guide {id}</h1>");
            format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\r\n{prefix}", prefix.len() + article.len())
        }).collect();
        Self {
            headers,
            article,
            served: (0..total).map(|_| AtomicUsize::new(0)).collect(),
            connections: AtomicUsize::new(0),
        }
    }

    async fn serve(&self, socket: TcpStream) -> Result<()> {
        socket.set_nodelay(true)?;
        let mut reader = BufReader::new(socket);
        let mut line = String::new();
        let mut response = Vec::new();
        loop {
            line.clear();
            if reader.read_line(&mut line).await? == 0 {
                return Ok(());
            }
            let id = match line.split_whitespace().nth(1) {
                Some("/") => Some(0),
                Some(p) => p.strip_prefix("/p/").and_then(|v| v.parse::<usize>().ok()),
                _ => None,
            };
            loop {
                line.clear();
                if reader.read_line(&mut line).await? == 0 {
                    return Ok(());
                }
                if line == "\r\n" {
                    break;
                }
            }
            if let Some(i) = id.filter(|&i| i < self.headers.len()) {
                let head = &self.headers[i];
                response.clear();
                response.extend_from_slice(head.as_bytes());
                response.extend_from_slice(self.article.as_bytes());
                self.served[i].fetch_add(1, Ordering::Relaxed);
                reader.get_mut().write_all(&response).await?;
            } else {
                reader
                    .get_mut()
                    .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")
                    .await?;
            }
        }
    }
}

pub struct Run {
    site: Arc<Site>,
    origin: String,
    pub root: String,
    pub count: usize,
    pub markdown: bool,
    pub workers: usize,
    seen: Vec<bool>,
    bytes: usize,
    start: Instant,
}

impl Run {
    pub async fn start() -> Result<Self> {
        let mut args = std::env::args().skip(1);
        let count = args
            .next()
            .map(|n| n.parse::<usize>())
            .transpose()?
            .unwrap_or(100_000);
        let markdown = match args.next().as_deref().unwrap_or("markdown") {
            "markdown" => true,
            "links" => false,
            _ => anyhow::bail!("Expected markdown or links"),
        };
        let workers = args
            .next()
            .map(|n| n.parse::<usize>())
            .transpose()?
            .unwrap_or(16);
        ensure!(
            (1..=1_000_000).contains(&count),
            "Expected 1 to 1000000 pages"
        );
        ensure!(
            (1..=80).contains(&workers) && args.next().is_none(),
            "Expected 1 to 80 workers"
        );
        let site = Arc::new(Site::new(count));
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let origin = format!("http://{}", listener.local_addr()?);
        let server = site.clone();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let site = server.clone();
                site.connections.fetch_add(1, Ordering::Relaxed);
                tokio::spawn(async move { site.serve(socket).await });
            }
        });
        Ok(Self {
            site,
            root: format!("{origin}/"),
            origin,
            count,
            markdown,
            workers,
            seen: vec![false; count],
            bytes: 0,
            start: Instant::now(),
        })
    }

    pub fn record(&mut self, url: &str, status: i64, markdown: Option<&str>) -> Result<()> {
        ensure!(status == 200, "HTTP {status} for {url}");
        let id = match url.strip_prefix(&self.origin).context("external URL")? {
            "/" => 0,
            p => p
                .strip_prefix("/p/")
                .context("unexpected path")?
                .parse::<usize>()?,
        };
        ensure!(
            id < self.count && !self.seen[id],
            "Unexpected or duplicate result: {url}"
        );
        ensure!(
            self.markdown == markdown.is_some(),
            "Unexpected output mode for {url}"
        );
        if let Some(text) = markdown {
            let heading = format!("# Field guide {id}");
            ensure!(
                text.lines().any(|line| line.trim() == heading)
                    && text.matches("A trail map shows distances").count() == 42
                    && text.contains("End of field guide."),
                "Incorrect Markdown for {url}: {:?}",
                text.chars().take(100).collect::<String>()
            );
            self.bytes += text.len();
        }
        self.seen[id] = true;
        Ok(())
    }

    pub fn finish(self, engine: &str) -> Result<()> {
        let seconds = self.start.elapsed().as_secs_f64();
        let checked = self.seen.iter().filter(|&&b| b).count();
        ensure!(
            checked == self.count,
            "Expected {} pages, checked {checked}",
            self.count
        );
        for (page, requests) in self.site.served.iter().enumerate() {
            let n = requests.load(Ordering::Relaxed);
            ensure!(n == 1, "Expected one fetch of page {page}, got {n}");
        }
        println!(
            "{}",
            json!({
                "engine":engine, "mode":if self.markdown {"markdown"} else {"links"},
                "workers":self.workers, "pages":checked, "requests": self.count,
                "connections":self.site.connections.load(Ordering::Relaxed),
                "markdownBytes":self.bytes, "seconds": seconds, "pagesPerSecond": self.count as f64/seconds,
            })
        );
        Ok(())
    }
}
