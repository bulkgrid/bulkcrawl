"""Shared wire format for the sync and async clients."""

from __future__ import annotations

import math
from typing import Any
from urllib.parse import quote, urlsplit

import httpx


class BulkcrawlError(Exception):
    """Client, connection or response failure."""


class APIError(BulkcrawlError):
    def __init__(self, response: httpx.Response):
        self.status_code = response.status_code
        self.request_id = response.headers.get("x-request-id")
        self.retry_after = response.headers.get("retry-after")
        try:
            self.data = response.json()
        except ValueError:
            self.data = None
        self.code = self.data.get("code") if isinstance(self.data, dict) else None
        super().__init__(f"API returned HTTP {self.status_code}")


class RequestTimeout(BulkcrawlError, TimeoutError):
    pass


class WaitTimeout(BulkcrawlError, TimeoutError):
    def __init__(self, run_id: str):
        self.run_id = run_id
        super().__init__("Polling expired. Resume with the same run ID.")


def duration(value: float) -> float:
    if not math.isfinite(value) or value <= 0:
        raise ValueError("Expected a positive timeout in seconds")
    return value


def segment(value: str) -> str:
    if not value or value in {".", ".."}:
        raise ValueError("Invalid resource ID")
    return quote(value, safe="")


def results_path(run_id: str, page: int, limit: int) -> str:
    if not all(type(v) is int and v > 0 for v in (page, limit)):
        raise ValueError("Invalid pagination")
    return f"/api/v1/runs/{segment(run_id)}/results?page={page}&limit={limit}"


def content_path(run_id: str, result_id: str, format: str) -> str:
    return f"/api/v1/runs/{segment(run_id)}/results/{segment(result_id)}/content?type={quote(format, safe='')}"


def settings(base_url: str, key: str | None, timeout: float) -> dict[str, Any]:
    url = urlsplit(base_url)
    local = url.hostname in ("localhost", "127.0.0.1", "::1")
    if (
        not url.hostname
        or url.username is not None
        or url.password is not None
        or url.path not in ("", "/")
        or url.query
        or url.fragment
        or "\\" in base_url
        or not (url.scheme == "https" or (local and url.scheme == "http"))
    ):
        raise ValueError("Expected an HTTPS origin or loopback HTTP origin")
    headers = {"user-agent": "bulkcrawl-python/0.1.0"}
    if key is not None:
        if not key or not all("!" <= c <= "~" for c in key):
            raise ValueError("Invalid API key")
        headers["x-api-key"] = key
    return {
        "base_url": base_url.rstrip("/"),
        "headers": headers,
        "timeout": duration(timeout),
        "follow_redirects": False,
        "trust_env": False,
    }


def decode(response: httpx.Response, *, text: bool, run: bool) -> Any:
    if not response.is_success:
        raise APIError(response)
    if text:
        return response.text
    try:
        value = response.json()
    except ValueError:
        raise BulkcrawlError("Invalid JSON response") from None
    if not isinstance(value, dict):
        raise BulkcrawlError("Expected a JSON object")
    if run and (
        not isinstance(value.get("id"), str)
        or not value["id"]
        or not isinstance(value.get("status"), str)
    ):
        raise BulkcrawlError("Invalid run response")
    return value


class Sync:
    def __init__(self, base_url: str, key: str | None, timeout: float):
        self._http = httpx.Client(**settings(base_url, key, timeout))
        self._timeout = timeout

    def _request(
        self,
        method: str,
        path: str,
        body: object = None,
        *,
        text: bool = False,
        run: bool = False,
        remaining: float | None = None,
    ) -> Any:
        timeout = min(remaining, self._timeout) if remaining is not None else self._timeout
        try:
            response = self._http.request(method, path, json=body, timeout=timeout)
        except httpx.TimeoutException:
            raise RequestTimeout("Request timed out") from None
        except httpx.HTTPError:
            raise BulkcrawlError("Request failed") from None
        return decode(response, text=text, run=run)

    def close(self) -> None:
        self._http.close()

    def __enter__(self):
        return self

    def __exit__(self, *exc: object) -> None:
        self.close()


class Async:
    def __init__(self, base_url: str, key: str | None, timeout: float):
        self._http = httpx.AsyncClient(**settings(base_url, key, timeout))

    async def _request(
        self, method: str, path: str, body: object = None, *, text: bool = False, run: bool = False
    ) -> Any:
        try:
            response = await self._http.request(method, path, json=body)
        except httpx.TimeoutException:
            raise RequestTimeout("Request timed out") from None
        except httpx.HTTPError:
            raise BulkcrawlError("Request failed") from None
        return decode(response, text=text, run=run)

    async def aclose(self) -> None:
        await self._http.aclose()

    async def __aenter__(self):
        return self

    async def __aexit__(self, *exc: object) -> None:
        await self.aclose()
