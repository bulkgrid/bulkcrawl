"""Bulkgrid hosted runs and Bulkcrawl self-hosted HTTP clients."""

from __future__ import annotations

import asyncio
import os
import time

from . import types
from ._transport import (
    APIError,
    Async,
    BulkcrawlError,
    RequestTimeout,
    Sync,
    WaitTimeout,
    content_path,
    duration,
    results_path,
    segment,
)

__all__ = [
    "APIError",
    "AsyncBulkcrawlCloud",
    "AsyncSelfHosted",
    "BulkcrawlCloud",
    "BulkcrawlError",
    "RequestTimeout",
    "SelfHosted",
    "WaitTimeout",
    "types",
]
_TERMINAL = {"completed", "failed", "cancelled"}


def _cloud_key(key: str | None) -> str:
    if key is None:
        key = os.getenv("BULKGRID_API_KEY")
    if not key:
        raise ValueError("A Bulkgrid API key is required")
    return key


class BulkcrawlCloud(Sync):
    """Submit hosted runs and retrieve results. Timeout values are seconds."""

    def __init__(
        self,
        api_key: str | None = None,
        *,
        base_url: str = "https://bulkgrid.com",
        timeout: float = 60,
    ):
        super().__init__(base_url, _cloud_key(api_key), timeout)

    def crawl(self, input: types.CloudCrawlInput) -> types.Run:
        return self._request("POST", "/api/v1/crawl", {**input, "type": "crawl"}, run=True)

    def deep_crawl(self, input: types.DeepCrawlInput) -> types.Run:
        return self._request(
            "POST", "/api/v1/deep-crawl", {**input, "type": "deep_crawl"}, run=True
        )

    def map(self, input: types.CloudMapInput) -> types.Run:
        return self._request("POST", "/api/v1/map", {**input, "type": "map"}, run=True)

    def extract(self, input: types.ExtractInput) -> types.Run:
        return self._request("POST", "/api/v1/extract", {**input, "type": "extract"}, run=True)

    def get_run(self, run_id: str) -> types.Run:
        return self._request("GET", f"/api/v1/runs/{segment(run_id)}", run=True)

    def cancel_run(self, run_id: str) -> dict[str, bool]:
        return self._request("POST", f"/api/v1/runs/{segment(run_id)}/cancel")

    def list_results(self, run_id: str, *, page: int = 1, limit: int = 50) -> types.Results:
        return self._request("GET", results_path(run_id, page, limit))

    def get_result_content(
        self, run_id: str, result_id: str, *, format: types.Format = "markdown"
    ) -> str:
        return self._request("GET", content_path(run_id, result_id, format), text=True)

    def wait_for_run(self, run_id: str, *, timeout: float = 120, interval: float = 1) -> types.Run:
        """Return the terminal run. A local timeout leaves the cloud run active."""
        duration(interval)
        end = time.monotonic() + duration(timeout)
        while (remaining := end - time.monotonic()) > 0:
            try:
                run = self._request(
                    "GET", f"/api/v1/runs/{segment(run_id)}", run=True, remaining=remaining
                )
            except RequestTimeout:
                if time.monotonic() >= end:
                    raise WaitTimeout(run_id) from None
                raise
            if run["status"] in _TERMINAL:
                return run
            time.sleep(max(0, min(interval, end - time.monotonic())))
        raise WaitTimeout(run_id)


class SelfHosted(Sync):
    """Connect to a self-hosted Bulkcrawl REST server."""

    def __init__(
        self,
        base_url: str = "http://127.0.0.1:8080",
        *,
        api_key: str | None = None,
        timeout: float = 190,
    ):
        key = os.getenv("BULKCRAWL_API_KEY") if api_key is None else api_key
        super().__init__(base_url, key, timeout)

    def health(self) -> dict[str, str]:
        return self._request("GET", "/health")

    def scrape(self, input: types.ScrapeInput) -> types.Page:
        return self._request("POST", "/v1/scrape", input)

    def crawl(self, input: types.CrawlInput) -> types.CrawlResult:
        return self._request("POST", "/v1/crawl", input)

    def map(self, input: types.MapInput) -> types.MapResult:
        return self._request("POST", "/v1/map", input)


class AsyncBulkcrawlCloud(Async):
    """Submit hosted runs and retrieve results. Timeout values are seconds."""

    def __init__(
        self,
        api_key: str | None = None,
        *,
        base_url: str = "https://bulkgrid.com",
        timeout: float = 60,
    ):
        super().__init__(base_url, _cloud_key(api_key), timeout)

    async def crawl(self, input: types.CloudCrawlInput) -> types.Run:
        return await self._request("POST", "/api/v1/crawl", {**input, "type": "crawl"}, run=True)

    async def deep_crawl(self, input: types.DeepCrawlInput) -> types.Run:
        return await self._request(
            "POST", "/api/v1/deep-crawl", {**input, "type": "deep_crawl"}, run=True
        )

    async def map(self, input: types.CloudMapInput) -> types.Run:
        return await self._request("POST", "/api/v1/map", {**input, "type": "map"}, run=True)

    async def extract(self, input: types.ExtractInput) -> types.Run:
        return await self._request(
            "POST", "/api/v1/extract", {**input, "type": "extract"}, run=True
        )

    async def get_run(self, run_id: str) -> types.Run:
        return await self._request("GET", f"/api/v1/runs/{segment(run_id)}", run=True)

    async def cancel_run(self, run_id: str) -> dict[str, bool]:
        return await self._request("POST", f"/api/v1/runs/{segment(run_id)}/cancel")

    async def list_results(self, run_id: str, *, page: int = 1, limit: int = 50) -> types.Results:
        return await self._request("GET", results_path(run_id, page, limit))

    async def get_result_content(
        self, run_id: str, result_id: str, *, format: types.Format = "markdown"
    ) -> str:
        return await self._request("GET", content_path(run_id, result_id, format), text=True)

    async def wait_for_run(
        self, run_id: str, *, timeout: float = 120, interval: float = 1
    ) -> types.Run:
        """Return the terminal run. A local timeout leaves the cloud run active."""
        duration(interval)

        async def poll() -> types.Run:
            while True:
                run = await self.get_run(run_id)
                if run["status"] in _TERMINAL:
                    return run
                await asyncio.sleep(interval)

        try:
            return await asyncio.wait_for(poll(), duration(timeout))
        except RequestTimeout:
            raise
        except TimeoutError:
            raise WaitTimeout(run_id) from None


class AsyncSelfHosted(Async):
    """Connect to a self-hosted Bulkcrawl REST server."""

    def __init__(
        self,
        base_url: str = "http://127.0.0.1:8080",
        *,
        api_key: str | None = None,
        timeout: float = 190,
    ):
        key = os.getenv("BULKCRAWL_API_KEY") if api_key is None else api_key
        super().__init__(base_url, key, timeout)

    async def health(self) -> dict[str, str]:
        return await self._request("GET", "/health")

    async def scrape(self, input: types.ScrapeInput) -> types.Page:
        return await self._request("POST", "/v1/scrape", input)

    async def crawl(self, input: types.CrawlInput) -> types.CrawlResult:
        return await self._request("POST", "/v1/crawl", input)

    async def map(self, input: types.MapInput) -> types.MapResult:
        return await self._request("POST", "/v1/map", input)
