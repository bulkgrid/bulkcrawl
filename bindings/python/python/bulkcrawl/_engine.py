import json
import re

from . import _native
from . import hooks as _hooks
from ._native import matches_url_path_filters as matchesUrlPathFilters
from ._native import generate_content_hash as generateContentHash, get_queryless_url as getQuerylessUrl
from ._native import is_crawlable_content_url as isCrawlableContentUrl


async def fetchTextContent(url: str, options: dict | None = None) -> dict:
    return json.loads(await _native.fetch_text_json(url, json.dumps(options or {})))


def isBrowserChallenge(block: dict | None = None) -> bool:
    return _native.is_browser_challenge(json.dumps(block))


class CrawlMemoryPressureError(Exception):
    def __init__(self, waitSeconds: float):
        super().__init__(f"Memory usage exceeded threshold for {waitSeconds:g} seconds")
        self.name = "CrawlMemoryPressureError"


async def _native_call(awaitable):
    try:
        return await awaitable
    except ValueError as error:
        match = re.fullmatch(r'Memory usage exceeded threshold for ([\d.]+) seconds', str(error))
        if match:
            raise CrawlMemoryPressureError(float(match.group(1))) from error
        raise


def normalizeUrl(input: str, options: dict | None = None) -> str | None:
    return _native.normalize_url(input, json.dumps(options or {}))


def normalizeIdentityUrl(input: str, options: dict | None = None) -> str | None:
    return _native.normalize_identity_url(input, (options or {}).get("base"))


def isUrlWithinCrawlScope(options: dict) -> bool:
    return _native.is_url_within_crawl_scope(json.dumps(options))


def summarizePathHierarchy(urls: list[str], options: dict | None = None) -> dict:
    return json.loads(_native.summarize_paths_json(urls, json.dumps(options or {})))


def buildConditionalHeaders(meta: dict | None = None) -> dict | None:
    if meta is None:
        return None
    headers = {}
    if etag := meta.get("etag"):
        headers["If-None-Match"] = etag
    if modified := meta.get("lastModified"):
        headers["If-Modified-Since"] = modified
    return headers


def extractConditionalResponseMeta(response) -> dict:
    headers = {key.lower(): value for key, value in response.headers.items()}
    return {"etag": headers.get("etag"), "lastModified": headers.get("last-modified")}


class bulkcrawl:
    async def close(self):
        await self._state.close_idle()

    def __init__(self, config=None):
        self._state = _native.ClientState()
        self._default_estimator = None
        if isinstance(config, dict) and config.get('chunking') is not None:
            config = dict(config)
            config['chunking'] = dict(config['chunking'])
            self._default_estimator = config['chunking'].pop('estimator', None)
        self._default_extractor = None
        if isinstance(config, dict) and callable((config.get('extraction') or {}).get('strategy', {}).get('run')):
            config = dict(config)
            config['extraction'] = dict(config['extraction'])
            config['extraction']['strategy'] = dict(config['extraction']['strategy'])
            self._default_extractor = config['extraction']['strategy'].pop('run')
            config['extraction']['strategy']['__callback'] = True
        self._config = _native.load_config_json(json.dumps(config or {}))

    @classmethod
    def fromConfigFile(cls, path):
        return cls(path)

    def _options(self, options):
        opts = dict(options or {})
        hooks = opts.pop('hooks', None)
        extract = self._default_extractor if opts.get('extraction') is None else None
        strategy = (opts.get('extraction') or {}).get('strategy') or {}
        if callable(strategy.get('run')):
            opts['extraction'] = dict(opts['extraction'])
            opts['extraction']['strategy'] = dict(strategy)
            extract = opts['extraction']['strategy'].pop('run')
            opts['extraction']['strategy']['__callback'] = True
        estimator = self._default_estimator
        if opts.get('chunking') is not None:
            opts['chunking'] = dict(opts['chunking'])
            estimator = opts['chunking'].pop('estimator', None)
        merged = json.loads(_native.config_options_json(self._config, json.dumps(opts)))
        if hooks is not None: merged['hooks'] = hooks
        if estimator is not None: merged["__chunkEstimator"] = estimator
        if extract is not None: merged["__extract"] = extract
        merged["__clientId"] = self._state.id
        return merged
    registerHook = staticmethod(_hooks.registerHook)
    registerHooks = staticmethod(_hooks.registerHooks)
    clearHooks = staticmethod(_hooks.clearHooks)
    getHookHandlers = staticmethod(_hooks.getHookHandlers)
    mergeHooks = staticmethod(_hooks.mergeHooks)
    def crawlMany(self, urls: list[str], options: dict | None = None):
        opts = self._options(options)
        stream = opts.pop("stream", False)
        concurrency = opts.pop("concurrency", opts.get("__memory", {}).get("maxSessionPermit", 80))
        hooks = opts.pop("hooks", None)
        estimator = opts.pop("__chunkEstimator", None)
        extract = opts.pop("__extract", None)

        async def results():
            if not urls:
                return
            bridge = _hooks.startBridge(hooks, estimator=estimator, extract=extract)
            try:
                batch = await (bridge.session if bridge else _native).start_batch(urls, json.dumps(opts), concurrency)
            except BaseException:
                if bridge: await bridge.close()
                raise
            try:
                while (value := await _native_call(batch.next_json())) is not None:
                    yield json.loads(value)
            finally:
                try: await batch.close()
                finally:
                    if bridge: await bridge.close()

        async def collect():
            return [item async for item in results()]

        return results() if stream else collect()

    async def crawlDeep(self, rootUrl: str, options: dict):
        opts = dict(options)
        stream = opts.pop("stream", False)
        scorers = opts.pop('urlScorers', None)
        crawl = self._options(opts.get('crawlOptions', {}))
        hooks = crawl.pop('hooks', None)
        estimator = crawl.pop('__chunkEstimator', None)
        extract = crawl.pop('__extract', None)
        opts['crawlOptions'] = crawl
        async def results():
            bridge = _hooks.startBridge(hooks, scorers, estimator, extract)
            try:
                batch = await (bridge.session if bridge else _native).start_deep(rootUrl, json.dumps(opts))
            except BaseException:
                if bridge: await bridge.close()
                raise
            try:
                while (value := await _native_call(batch.next_json())) is not None:
                    yield json.loads(value)
            finally:
                try: await batch.close()
                finally:
                    if bridge: await bridge.close()
        return results() if stream else [item async for item in results()]

    async def smartCrawl(self, root: str, options: dict):
        opts = dict(options)
        crawl = dict(opts.get('crawl') or {})
        crawl_options = self._options(crawl.get('crawlOptions'))
        hooks = crawl_options.pop('hooks', None)
        estimator = crawl_options.pop('__chunkEstimator', None)
        extract = crawl_options.pop('__extract', None)
        crawl['crawlOptions'] = crawl_options
        opts['crawl'] = crawl
        async def results():
            bridge = _hooks.startBridge(hooks, estimator=estimator, extract=extract)
            batch = None
            try:
                batch = await (bridge.session if bridge else _native).start_smart(root, json.dumps(opts))
                while (value := await _native_call(batch.next_json())) is not None:
                    yield json.loads(value)
            finally:
                try:
                    if batch: await batch.close()
                finally:
                    if bridge: await bridge.close()
        return results() if opts.get('stream') else [item async for item in results()]

    async def seedUrls(self, domain: str, options: dict | None = None):
        return (await self.seedUrlsWithStats(domain, options))['seeds']

    async def seedUrlsWithStats(self, domain: str, options: dict | None = None):
        options = dict(options or {})
        policy = json.loads(_native.config_options_json(self._config, "{}")).get("networkPolicy")
        if policy == "public" or (policy and not options.get("networkPolicy")):
            options["networkPolicy"] = policy
        return json.loads(await _native.seed_domain_json(domain, json.dumps(options)))

    async def map(self, url: str, options: dict | None = None) -> dict:
        return json.loads(await _native.map_json(url, json.dumps(options or {})))

    async def crawlUrl(self, url: str, options: dict | None = None) -> dict:
        opts = self._options(options)
        bridge = _hooks.startBridge(opts.pop('hooks', None), estimator=opts.pop('__chunkEstimator', None), extract=opts.pop('__extract', None))
        if not bridge:
            return json.loads(await _native_call(_native.crawl_url_json(url, json.dumps(opts))))
        batch = None
        try:
            batch = await bridge.session.start_batch([url], json.dumps(opts), 1)
            return json.loads(await _native_call(batch.next_json()))
        finally:
            try:
                if batch: await batch.close()
            finally:
                await bridge.close()

async def closeProxyDispatchers():
    pass  # Native HTTP agents are per-request, with no shared proxy pool.
