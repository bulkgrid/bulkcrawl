mod engine;
#[cfg(feature = "mcp")]
mod mcp;
mod options;
#[cfg(any(feature = "mcp", feature = "rest"))]
mod requests;
#[cfg(feature = "rest")]
mod rest;

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use options::PageOptions;
use serde_json::Value;
use std::{io::Write, path::PathBuf, process::ExitCode};
use tokio_util::sync::CancellationToken;

#[derive(Parser)]
#[command(
    name = "bulkcrawl",
    version,
    about = "Scrape, crawl and map websites locally"
)]
struct Cli {
    /// JSON/YAML crawler configuration. PROXY is read from the process environment.
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// Restrict crawler and browser connections to public addresses.
    #[arg(long, global = true)]
    public_only: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    #[command(flatten)]
    Local(Box<Operation>),
    /// Serve the self-hosted HTTP API. Set BULKCRAWL_API_KEY for authentication.
    #[cfg(feature = "rest")]
    Serve(rest::Settings),
    /// Serve local crawling and interactive browser tools over MCP stdio.
    #[cfg(feature = "mcp")]
    Mcp,
}

#[derive(Subcommand)]
enum Operation {
    /// Fetch one URL and print its crawl result as JSON.
    Scrape {
        url: String,
        #[command(flatten)]
        options: PageOptions,
        /// Print only Markdown instead of JSON.
        #[arg(long)]
        markdown: bool,
        /// Save the result to this file instead of stdout.
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Crawl a bounded section, staying under the starting URL's path.
    Crawl {
        url: String,
        #[command(flatten)]
        options: PageOptions,
        #[arg(long, default_value_t = 20)]
        max_pages: usize,
        #[arg(long, default_value_t = 2)]
        max_depth: u32,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Discover public URLs from robots.txt and sitemaps (no browser).
    Map {
        url: String,
        #[arg(long, default_value_t = 100)]
        limit: usize,
        #[arg(long)]
        search: Option<String>,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("Tokio runtime");
    let result = runtime.block_on(run(cli));
    // Blocking HTTP workers observe cancellation and their own deadlines. Do
    // not let a stalled remote socket prevent Ctrl-C/EOF from ending the CLI.
    runtime.shutdown_timeout(std::time::Duration::from_secs(3));
    match result {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("bulkcrawl: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> Result<u8> {
    let mut engine = engine::Engine::new(cli.config.as_deref())?;
    engine.public_only = cli.public_only;
    let ct = CancellationToken::new();
    let signal = tokio::spawn({
        let ct = ct.clone();
        async move {
            shutdown_signal().await;
            ct.cancel();
        }
    });
    let result = match cli.command {
        Command::Local(operation) => {
            let result = execute(&engine, *operation, &ct).await;
            engine.close().await;
            result
        }
        #[cfg(feature = "mcp")]
        Command::Mcp => mcp::serve(engine, ct.clone()).await.map(|_| 0),
        #[cfg(feature = "rest")]
        Command::Serve(settings) => {
            ensure!(
                !cli.public_only || !settings.allow_private,
                "--public-only conflicts with --allow-private"
            );
            engine.public_only = !settings.allow_private;
            let result = rest::serve(engine, settings, ct).await;
            signal.abort();
            return result.map(|_| 0);
        }
    };
    signal.abort();
    if ct.is_cancelled() {
        return Ok(130);
    }
    result
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("SIGTERM handler");
        tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = term.recv() => {} }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

async fn execute(
    engine: &engine::Engine,
    command: Operation,
    ct: &CancellationToken,
) -> Result<u8> {
    let (result, output, markdown) = match command {
        Operation::Scrape {
            url,
            mut options,
            markdown,
            output,
        } => {
            if markdown {
                ensure!(
                    options
                        .formats
                        .as_ref()
                        .is_none_or(|f| f.iter().any(|f| f == "markdown")),
                    "--markdown requires the markdown format"
                );
                options
                    .formats
                    .get_or_insert_with(|| vec!["markdown".into()]);
            }
            (engine.scrape(url, &options, ct).await?, output, markdown)
        }
        Operation::Crawl {
            url,
            options,
            max_pages,
            max_depth,
            output,
        } => (
            engine
                .crawl(url, &options, max_pages, max_depth, ct)
                .await?,
            output,
            false,
        ),
        Operation::Map {
            url,
            limit,
            search,
            output,
        } => (engine.map(url, limit, search, ct).await?, output, false),
    };
    let success = result["success"] == true;
    let content = if markdown {
        ensure!(
            success,
            "{}",
            result
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("Crawl failed")
        );
        result
            .pointer("/data/markdown/content")
            .and_then(Value::as_str)
            .context("No Markdown returned")?
            .to_owned()
    } else {
        serde_json::to_string_pretty(&result)?
    };
    if let Some(path) = output {
        std::fs::write(path, content).context("Could not write output file")?;
    } else {
        writeln!(std::io::stdout().lock(), "{content}")?;
    }
    Ok(if success { 0 } else { 1 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::{CommandFactory, error::ErrorKind};

    #[test]
    fn commands_match_enabled_features() {
        let cli = Cli::command();
        for operation in ["scrape", "crawl", "map"] {
            assert!(Cli::try_parse_from(["bulkcrawl", operation, "https://example.com"]).is_ok());
        }
        for (command, enabled) in [
            ("mcp", cfg!(feature = "mcp")),
            ("serve", cfg!(feature = "rest")),
        ] {
            assert_eq!(cli.find_subcommand(command).is_some(), enabled, "{command}");
            let parsed = Cli::try_parse_from(["bulkcrawl", command]);
            if enabled {
                assert!(parsed.is_ok(), "{command}");
            } else {
                assert_eq!(parsed.err().unwrap().kind(), ErrorKind::InvalidSubcommand);
            }
        }
    }
}
