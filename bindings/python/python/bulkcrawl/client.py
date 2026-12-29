"""One completed-result interface for native crawling, REST and Bulkgrid Cloud."""

from __future__ import annotations

import asyncio
from contextlib import aclosing
from typing import Literal

from .api import AsyncBulkcrawlCloud, AsyncSelfHosted, BulkcrawlError, types

Mode = Literal["server", "cloud"]


def _options(formats: list[types.Format] | None) -> types.PageOptions:
    if formats is None:
        formats = ["markdown"]
    if not isinstance(formats, list) or not formats or any(
        f not in ("markdown", "cleanHtml", "rawHtml", "text", "links") for f in formats
    ):
        raise ValueError("Invalid output formats")
    return {"formats": formats}


class AsyncBulkCrawl:
    """Use native crawling by default, api_url for REST, or api_key for Cloud."""

    def __init__(
        self,
        *,
        api_url: str | None = None,
        api_key: str | None = None,
        mode: Mode | None = None,
        network_policy: Literal["local", "public"] | None = None,
        timeout: float | None = None,
    ):
        self._native = None
        self._server = None
        self._cloud = None
        self._closed = False
        if network_policy is not None and (mode or api_key is not None or api_url is not None):
            raise ValueError("network_policy requires a native client")
        if mode not in (None, "server", "cloud"):
            raise ValueError("Invalid mode")
        if mode == "server" or (api_url is not None and mode != "cloud"):
            self._server = AsyncSelfHosted(
                "http://127.0.0.1:8080" if api_url is None else api_url,
                api_key=api_key, timeout=190 if timeout is None else timeout,
            )
        elif mode == "cloud" or api_key is not None:
            if api_url is not None and not api_key:
                raise ValueError("A custom cloud origin requires an explicit API key")
            self._cloud = AsyncBulkcrawlCloud(
                api_key, base_url="https://bulkgrid.com" if api_url is None else api_url,
                timeout=60 if timeout is None else timeout,
            )
        else:
            if timeout is not None:
                raise ValueError("A request timeout requires a remote client")
            from ._engine import bulkcrawl

            self._native = bulkcrawl({"networkPolicy": network_policy} if network_policy else {})

    def _check_open(self):
        if self._closed:
            raise RuntimeError("The BulkCrawl client is closed")

    async def __aenter__(self):
        self._check_open()
        return self

    async def __aexit__(self, *exc):
        await self.aclose()

    async def aclose(self) -> None:
        if self._closed:
            return
        self._closed = True
        if self._native is not None:
            await self._native.close()
        else:
            await (self._server or self._cloud).aclose()

    async def scrape(self, url: str, *, formats: list[types.Format] | None = None) -> types.Page:
        """Fetch one page. Cloud mode waits for completion and downloads the content."""
        self._check_open()
        options = _options(formats)
        if self._native is not None:
            return await self._native.crawlUrl(url, options)
        if self._server is not None:
            return await self._server.scrape({"url": url, "options": options})
        run = await self._cloud.crawl({"urls": [url], "options": dict(options)})
        pages = await self._pages(run, options["formats"], 1)
        if not pages:
            raise BulkcrawlError("Cloud scrape returned no page")
        return pages[0]

    async def crawl(
        self, url: str, *, max_pages: int = 20, max_depth: int = 2,
        formats: list[types.Format] | None = None,
    ) -> types.CrawlResult:
        """Follow links under the start path, up to the supplied limits."""
        self._check_open()
        if type(max_pages) is not int or max_pages < 1 or type(max_depth) is not int or max_depth < 0:
            raise ValueError("Invalid crawl limits")
        options = _options(formats)
        if self._server is not None:
            return await self._server.crawl({
                "url": url, "options": options, "maxPages": max_pages, "maxDepth": max_depth,
            })
        config = {"maxPages": max_pages, "maxDepth": max_depth, "restrictToStartPath": True}
        if self._native is not None:
            stream = await self._native.crawlDeep(url, {
                **config, "crawlOptions": {**options, "respectRobotsTxt": True}, "stream": True,
            })
            pages = []
            async with aclosing(stream):
                async for page in stream:
                    pages.append(page)
                    if len(pages) == max_pages:
                        break
        elif max_depth == 0:
            pages = [await self.scrape(url, formats=formats)]
        else:
            run = await self._cloud.deep_crawl({
                "url": url, "config": config, "options": dict(options),
            })
            pages = await self._pages(run, options["formats"], max_pages)
        return {
            "success": bool(pages) and all(page["success"] for page in pages),
            "pages": pages, "maxPages": max_pages, "maxDepth": max_depth,
        }

    async def map(self, url: str, *, limit: int = 100, search: str | None = None) -> types.MapResult:
        """Discover links. Search filters discovered URLs."""
        self._check_open()
        if type(limit) is not int or limit < 1:
            raise ValueError("Invalid link limit")
        config = {"limit": limit}
        if search is not None:
            config["search"] = search
        if self._native is not None:
            return await self._native.map(url, config)
        if self._server is not None:
            return await self._server.map({"url": url, **config})
        run = await self._cloud.map({"url": url, "config": config})
        result = (await self._finish(run)).get("result_data")
        if not isinstance(result, dict) or not isinstance(result.get("links"), list):
            raise BulkcrawlError("Missing map links")
        return result

    async def _finish(self, run: types.Run) -> types.Run:
        done = await self._cloud.wait_for_run(run["id"])
        if done["status"] != "completed":
            raise BulkcrawlError(f"Cloud run {run['id']} {done['status']}")
        return done

    async def _pages(
        self, run: types.Run, formats: list[types.Format], maximum: int,
    ) -> list[types.Page]:
        await self._finish(run)
        pages: list[types.Page] = []
        index = 1
        while len(pages) < maximum:
            batch = await self._cloud.list_results(run["id"], page=index, limit=50)
            rows, total = batch.get("results"), batch.get("total")
            if (not isinstance(rows, list) or type(total) is not int or total < 0
                    or (not rows and total > len(pages))):
                raise BulkcrawlError("Invalid cloud results")
            for row in rows:
                if not isinstance(row, dict) or not row.get("url") or not row.get("id"):
                    raise BulkcrawlError("Missing page URL or ID")
                status = row.get("status_code")
                if row.get("error_message") or (status is not None and status >= 400):
                    pages.append({
                        "url": row["url"], "success": False, "data": None,
                        "error": {"code": "CRAWL_ERROR", "statusCode": status,
                                  "message": row.get("error_message") or f"HTTP {status}"},
                    })
                else:
                    data = {"status": status, "redirectedUrl": row.get("final_url") or row["url"],
                            "metadata": row.get("metadata")}
                    for fmt in formats:
                        if fmt == "links":
                            data["links"] = row.get("links") or []
                            continue
                        text = await self._cloud.get_result_content(run["id"], row["id"], format=fmt)
                        data[fmt] = {"content": text, "wordCount": len(text.split()),
                                     "contentLength": len(text.encode("utf-16-le")) // 2}
                    pages.append({"url": row["url"], "success": True, "data": data})
                if len(pages) == maximum:
                    break
            if len(pages) >= total:
                break
            index += 1
        return pages


def _require_sync():
    try:
        asyncio.get_running_loop()
    except RuntimeError:
        return
    raise RuntimeError("Use AsyncBulkCrawl inside a running event loop")


class BulkCrawl:
    """Synchronous client. Use a with block or call close() when finished."""

    def __init__(
        self,
        *,
        api_url: str | None = None,
        api_key: str | None = None,
        mode: Mode | None = None,
        network_policy: Literal["local", "public"] | None = None,
        timeout: float | None = None,
    ):
        _require_sync()
        self._client = AsyncBulkCrawl(
            api_url=api_url, api_key=api_key, mode=mode, timeout=timeout, network_policy=network_policy,
        )
        self._loop = asyncio.new_event_loop()

    def __enter__(self):
        self._client._check_open()
        return self

    def __exit__(self, *exc):
        self.close()

    def close(self) -> None:
        if self._loop.is_closed():
            return
        _require_sync()
        try:
            self._loop.run_until_complete(self._client.aclose())
            self._loop.run_until_complete(self._loop.shutdown_asyncgens())
            self._loop.run_until_complete(self._loop.shutdown_default_executor())
        finally:
            self._loop.close()

    def _run(self, method, *args, **kwargs):
        _require_sync()
        self._client._check_open()
        return self._loop.run_until_complete(method(*args, **kwargs))

    def scrape(self, url: str, *, formats: list[types.Format] | None = None) -> types.Page:
        return self._run(self._client.scrape, url, formats=formats)

    def crawl(
        self, url: str, *, max_pages: int = 20, max_depth: int = 2,
        formats: list[types.Format] | None = None,
    ) -> types.CrawlResult:
        return self._run(
            self._client.crawl, url, max_pages=max_pages, max_depth=max_depth, formats=formats,
        )

    def map(self, url: str, *, limit: int = 100, search: str | None = None) -> types.MapResult:
        return self._run(self._client.map, url, limit=limit, search=search)
