import asyncio
import json
import sys
from bulkcrawl import bulkcrawl


async def main(urls):
    if not urls:
        raise SystemExit("Provide at least one HTTP or HTTPS URL")
    client = bulkcrawl()
    failed = False
    try:
        pages = client.crawlMany(urls, {
            "stream": True, "concurrency": 4, "useHttp": True,
            "httpOnly": True, "formats": ["markdown"],
        })
        async for page in pages:
            if not page["success"]:
                print(page["url"], page["error"]["message"], file=sys.stderr)
                failed = True
                continue
            print(json.dumps({"url": page["url"], "markdown": page["data"]["markdown"]["content"]}))
    finally:
        await client.close()
    return int(failed)


if __name__ == "__main__":
    sys.exit(asyncio.run(main(sys.argv[1:])))
