"""Native crawling, self-hosted REST and Bulkgrid Cloud."""

from importlib import import_module
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from .client import AsyncBulkCrawl as AsyncBulkCrawl, BulkCrawl as BulkCrawl
    from ._engine import (
        bulkcrawl as bulkcrawl,
        CrawlMemoryPressureError as CrawlMemoryPressureError,
        fetchTextContent as fetchTextContent,
        isBrowserChallenge as isBrowserChallenge,
        normalizeUrl as normalizeUrl,
        normalizeIdentityUrl as normalizeIdentityUrl,
        isUrlWithinCrawlScope as isUrlWithinCrawlScope,
        summarizePathHierarchy as summarizePathHierarchy,
        buildConditionalHeaders as buildConditionalHeaders,
        extractConditionalResponseMeta as extractConditionalResponseMeta,
        closeProxyDispatchers as closeProxyDispatchers,
        matchesUrlPathFilters as matchesUrlPathFilters,
        generateContentHash as generateContentHash,
        getQuerylessUrl as getQuerylessUrl,
        isCrawlableContentUrl as isCrawlableContentUrl,
    )
    from .api import (
        APIError as APIError,
        AsyncBulkcrawlCloud as AsyncBulkcrawlCloud,
        AsyncSelfHosted as AsyncSelfHosted,
        BulkcrawlCloud as BulkcrawlCloud,
        BulkcrawlError as BulkcrawlError,
        RequestTimeout as RequestTimeout,
        SelfHosted as SelfHosted,
        WaitTimeout as WaitTimeout,
        types as types,
    )

_NATIVE = (
    "bulkcrawl",
    "CrawlMemoryPressureError",
    "fetchTextContent",
    "isBrowserChallenge",
    "normalizeUrl",
    "normalizeIdentityUrl",
    "isUrlWithinCrawlScope",
    "summarizePathHierarchy",
    "buildConditionalHeaders",
    "extractConditionalResponseMeta",
    "closeProxyDispatchers",
    "matchesUrlPathFilters",
    "generateContentHash",
    "getQuerylessUrl",
    "isCrawlableContentUrl",
)
_API = (
    "APIError",
    "AsyncBulkcrawlCloud",
    "AsyncSelfHosted",
    "BulkcrawlCloud",
    "BulkcrawlError",
    "RequestTimeout",
    "SelfHosted",
    "WaitTimeout",
    "types",
)
_CLIENT = ("BulkCrawl", "AsyncBulkCrawl")
__all__ = [*_CLIENT, *_NATIVE, *_API]


def __getattr__(name: str):
    """Load each implementation only when the caller uses its public API."""
    if name in _NATIVE:
        module = "._engine"
    elif name in _CLIENT:
        module = ".client"
    elif name in _API:
        module = ".api"
    else:
        raise AttributeError(f"module {__name__!r} has no attribute {name!r}")
    value = getattr(import_module(module, __name__), name)
    globals()[name] = value
    return value


def __dir__():
    return sorted(set(globals()) | set(__all__))
