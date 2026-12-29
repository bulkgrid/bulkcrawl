"""Use the installed distribution, including both sync and async transports."""

import asyncio
import os
import sys

from bulkcrawl import (
    APIError,
    AsyncBulkCrawl,
    BulkCrawl,
    AsyncBulkcrawlCloud,
    AsyncSelfHosted,
    BulkcrawlCloud,
    BulkcrawlError,
    SelfHosted,
    WaitTimeout,
)

base = os.environ["BULKCRAWL_FIXTURE_URL"]
server = os.environ["BULKCRAWL_TEST_URL"]
target = {"url": base + "/docs", "options": {"browser": "never", "stealth": False}}


def check_sync():
    try:
        BulkCrawl(mode="cloud", api_url=base)
        raise AssertionError("A custom cloud origin must require an explicit key")
    except ValueError:
        pass
    with BulkCrawl(api_url=server) as rest:
        assert "Inventory" in rest.scrape(target["url"])["data"]["markdown"]["content"]
        assert len(rest.crawl(target["url"], max_pages=2, max_depth=1)["pages"]) == 2
    with BulkCrawl(api_url=base, api_key=os.environ["BULKGRID_API_KEY"], mode="cloud") as hosted:
        assert hosted.scrape(base)["data"]["markdown"]["content"] == "# Inventory 🦀"
        result = hosted.crawl(base, max_pages=2)
        assert not result["success"] and result["pages"][1]["error"]["statusCode"] == 404
        assert hosted.map(base)["links"][0]["url"] == base
        assert len(hosted.crawl(base, max_depth=0)["pages"]) == 1
    with SelfHosted(server) as local, BulkcrawlCloud(base_url=base) as api:
        assert local.health()["status"] == "ok"
        assert "Inventory" in local.scrape(target)["data"]["markdown"]["content"]
        assert len(local.crawl(dict(target, maxPages=2, maxDepth=1))["pages"]) == 2
        try:
            local.map({"url": base})
            raise AssertionError("map must be public only")
        except APIError as exc:
            assert exc.status_code == 403
        assert api.crawl({"urls": [base]})["id"] == "run"
        assert api.map({"url": base})["status"] == "pending"
        assert api.deep_crawl({"url": base})["status"] == "pending"
        api.extract({"urls": [base], "query": "title", "schema": {"type": "object"}})
        assert api.wait_for_run("run")["status"] == "completed"
        for state in ("failed", "cancelled"):
            assert api.wait_for_run(state)["status"] == state
        assert api.list_results("run", page=2, limit=1)["results"][0]["id"] == "a/b"
        assert api.get_result_content("run", "a/b") == "# Inventory 🦀"
        assert api.cancel_run("run")["success"]
        try:
            api.wait_for_run("pending", timeout=0.1, interval=0.01)
            raise AssertionError("poll should time out")
        except WaitTimeout as exc:
            assert exc.run_id == "pending"
        for name, status in [("moved", 307), ("limited", 429)]:
            try:
                api.get_run(name)
                raise AssertionError("expected HTTP error")
            except APIError as exc:
                assert exc.status_code == status and os.environ["BULKGRID_API_KEY"] not in str(exc)
                if status == 429:
                    assert exc.request_id == "abc" and exc.retry_after == "3"
        for name, error in [("bad", BulkcrawlError), ("..", ValueError)]:
            try:
                api.get_run(name)
                raise AssertionError("expected invalid data")
            except error:
                pass
    for url in ["http://example.org", "https://a:b@example.org", "https://example.org/a"]:
        try:
            BulkcrawlCloud(base_url=url)
            raise AssertionError("expected invalid URL")
        except ValueError:
            pass


async def check_async():
    assert "bulkcrawl._native" not in sys.modules
    async with AsyncBulkCrawl(api_url=server) as rest:
        assert (await rest.scrape(target["url"]))["success"]
    assert "bulkcrawl._native" not in sys.modules
    async with AsyncBulkCrawl(network_policy="local") as native:
        assert (await native.scrape(target["url"]))["success"]
        assert len((await native.crawl(target["url"], max_pages=2, max_depth=1))["pages"]) == 2
    from bulkcrawl import bulkcrawl
    client = bulkcrawl()
    try:
        assert not hasattr(client, "seedSearch")
        try:
            await client.seedUrls(base, {"sources": ["search"]})
            raise AssertionError("Expected unsupported seed source to fail")
        except ValueError as exc:
            assert "Unknown seeding source" in str(exc)
        page = await client.crawlUrl(target["url"], {"httpOnly": True, "useHttp": True, "formats": ["markdown"]})
        assert "Inventory" in page["data"]["markdown"]["content"]
    finally:
        await client.close()
    async with AsyncSelfHosted(server) as local, AsyncBulkcrawlCloud(base_url=base) as api:
        assert (await local.health())["status"] == "ok"
        assert (await local.scrape(target))["success"]
        assert len((await local.crawl(dict(target, maxPages=2, maxDepth=1)))["pages"]) == 2
        assert (await api.crawl({"urls": [base]}))["id"] == "run"
        assert (await api.map({"url": base}))["status"] == "pending"
        await api.deep_crawl({"url": base})
        await api.extract({"urls": [base], "query": "title", "schema": {"type": "object"}})
        assert (await api.wait_for_run("run"))["status"] == "completed"
        assert (await api.list_results("run", page=2, limit=1))["total"] == 2
        assert (await api.get_result_content("run", "a/b")) == "# Inventory 🦀"
        assert (await api.cancel_run("run"))["success"]
        try:
            await api.wait_for_run("pending", timeout=0.1, interval=0.01)
            raise AssertionError("poll should time out")
        except WaitTimeout:
            pass


check_sync()
asyncio.run(check_async())
with BulkCrawl() as native:
    assert "Inventory" in native.scrape(target["url"])["data"]["markdown"]["content"]
print("Python SDK checks passed")
