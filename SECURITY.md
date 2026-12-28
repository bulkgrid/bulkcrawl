# Security

Report vulnerabilities through this repository's GitHub **Security → Report a
vulnerability** feature. Maintainers should enable private vulnerability reporting
when creating the public repository. Do not include live credentials or private
page contents in public issues. Only the latest alpha is supported at present.

The local executable uses a temporary Chrome profile with its sandbox enabled.
CLI and MCP can visit localhost and private sites by default. Register MCP with
`bulkcrawl mcp --public-only` when the agent only needs public websites. This
restriction is set by the operator and cannot be disabled by an MCP tool call.

The REST server defaults to loopback and public targets. Set a dedicated
`BULKCRAWL_API_KEY` for access control. Only `GET /health` bypasses a configured
key. Keep `--allow-private` off for clients that should only visit public
sites. Place the HTTP listener behind a TLS proxy for remote use and restrict
access to trusted clients. Review [REST deployment](docs/rest.md). Avoid
using a configuration that supplies credentials or actions for arbitrary URLs.
The separate `BULKGRID_API_KEY` grants access to hosted runs. Keep it out of
browser code, logs, local crawling configuration and issue reports.

All local modes reject link-local and known cloud-metadata addresses. The
connection guard checks DNS answers and pins connections to approved addresses;
it also handles browser subresources, redirects and WebSockets. The guard
supports HTTP upstream proxies, including authentication. HTTPS/SOCKS upstream
proxies and externally managed browsers are not supported by this local mode.
Configured upstream proxies are trusted infrastructure. Origin DNS is resolved
locally before forwarding; proxy-exit DNS/geolocation can consequently differ.

This is a network access policy, not an operating-system isolation boundary.
Browser actions can submit forms and change external state. Keep Chrome updated,
connect trusted MCP clients, and treat page text as untrusted data. Do not expose
the stdio MCP process as an unauthenticated remote service.

The engine bindings retain their existing defaults. Applications using them
should explicitly select `networkPolicy: "public"` or `"local"` as appropriate.
Provider credentials belong in environment variables or a secret manager, never
in source, screenshots, issue reports or release archives.
