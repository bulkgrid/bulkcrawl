"""Inputs use the same JSON field names as the wire contract."""

from typing import Any, Literal, TypedDict

Format = Literal["markdown", "cleanHtml", "rawHtml", "links", "text"]


class PageOptions(TypedDict, total=False):
    browser: Literal["always", "never", "auto"]
    stealth: bool
    formats: list[Format]
    timeout: int
    waitAfterLoad: int
    waitForSelector: str
    languages: list[str]
    timezone: str
    respectRobotsTxt: bool
    crawlDelayMs: int
    pacingMinMs: int
    pacingMaxMs: int


class _Url(TypedDict):
    url: str


class ScrapeInput(_Url, total=False):
    options: PageOptions


class CrawlInput(ScrapeInput, total=False):
    maxPages: int
    maxDepth: int


class MapInput(_Url, total=False):
    limit: int
    search: str


class _Urls(TypedDict):
    urls: list[str]


class CloudCrawlInput(_Urls, total=False):
    config: dict[str, Any]
    options: dict[str, Any]
    strategy: Literal["lexical", "embedding"]


class CloudMapInput(_Url, total=False):
    config: dict[str, Any]


class DeepCrawlInput(CloudMapInput, total=False):
    options: dict[str, Any]


class _Extraction(_Urls):
    query: str
    schema: dict[str, Any]


class ExtractInput(_Extraction, total=False):
    maxRetries: int


class Run(TypedDict):
    id: str
    status: Literal["pending", "processing", "completed", "failed", "cancelled"]


class Results(TypedDict):
    results: list[dict[str, Any]]
    page: int
    limit: int
    total: int


class _Page(_Url):
    success: bool
    data: dict[str, Any] | None


class Page(_Page, total=False):
    error: dict[str, Any]


class CrawlResult(TypedDict):
    success: bool
    maxPages: int
    maxDepth: int
    pages: list[Page]


class _MapResult(TypedDict):
    success: bool
    links: list[_Url]


class MapResult(_MapResult, total=False):
    warnings: list[str]
