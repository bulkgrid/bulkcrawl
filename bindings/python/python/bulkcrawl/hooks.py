"""Thin callback transport; browser commands and crawl lifecycle stay in Rust."""
import asyncio
import inspect
import json
import warnings
from . import _native

NAMES = ('onBrowserCreated','onContextCreated','onPageCreated','onExecutionStarted','beforeGoto','afterGoto','beforeRetrieveHtml','beforeReturnResult','onExecutionEnded','onError')
_registered = {}

def registerHook(name, handler):
    if name not in NAMES or not callable(handler):
        raise ValueError('Invalid hook registration')
    handlers = _registered.setdefault(name, [])
    if not any(item is handler for item in handlers):
        handlers.append(handler)
    def dispose():
        current = _registered.get(name, [])
        current[:] = [item for item in current if item is not handler]
        if not current:
            _registered.pop(name, None)
    return dispose

def registerHooks(hooks):
    return [registerHook(name, hooks[name]) for name in NAMES if hooks.get(name)]

def clearHooks():
    _registered.clear()

def getHookHandlers(name):
    return list(_registered.get(name, []))

async def _call(handler, payload):
    result = handler(payload)
    if inspect.isawaitable(result):
        await result

def mergeHooks(*sources):
    composed = {}
    for name in NAMES:
        handlers = getHookHandlers(name) + [source[name] for source in sources if source and source.get(name)]
        if not all(callable(handler) for handler in handlers):
            raise TypeError('Hook must be callable')
        if handlers:
            async def invoke(payload, handlers=handlers):
                for handler in handlers:
                    await _call(handler, payload)
            composed[name] = invoke
    return composed or None

class Locator:
    def __init__(self, page, selector, index=None):
        self._page, self._selector, self._index = page, selector, index
    def _run(self, op, **args):
        return self._page._command('locator', selector=self._selector, index=self._index, op=op, **args)
    def nth(self, index):
        if type(index) is not int or abs(index) > 9007199254740991:
            raise ValueError('Invalid locator index')
        return Locator(self._page, self._selector, index)
    def first(self): return self.nth(0)
    def last(self): return self.nth(-1)
    def count(self): return self._run('count')
    def allTextContents(self): return self._run('allTextContents')
    def textContent(self): return self._run('textContent')
    def innerText(self): return self._run('innerText')
    def getAttribute(self, name): return self._run('getAttribute', name=name)
    def isVisible(self): return self._run('isVisible')
    def waitFor(self, options=None): return self._run('waitFor', options=options)
    def click(self): return self._run('click')
    def fill(self, text): return self._run('fill', text=text)

class Page:
    def locator(self, selector): return Locator(self, selector)
    def __init__(self, session, event_id):
        self._session, self._id = session, event_id
        self.keyboard = self.Keyboard(self)
        self.mouse = self.Mouse(self)
    async def _command(self, method, **args):
        return json.loads(await self._session.command(self._id, json.dumps({'method': method, **args})))
    async def setExtraHTTPHeaders(self, headers): return await self._command('setExtraHTTPHeaders', headers=headers)
    async def setViewportSize(self, viewportSize): return await self._command('setViewportSize', viewportSize=viewportSize)
    async def addInitScript(self, expression): return await self._command('addInitScript', expression=expression)
    async def goto(self, url, options=None):
        response = await self._command('goto', url=url, options=options)
        return self.Response(response) if response is not None else None
    async def waitForFunction(self, expression, options=None):
        return await self._command('waitForFunction', expression=expression, options=options)
    class Response:
        def __init__(self, data): self._data = data
        def url(self): return self._data['url']
        def status(self): return self._data['status']
        def ok(self): return 200 <= self.status() < 300
        def headers(self): return self._data['headers']
    async def click(self, selector): return await self._command('click', selector=selector)
    async def fill(self, selector, text): return await self._command('fill', selector=selector, text=text)
    async def waitForSelector(self, selector, options=None): return await self._command('waitForSelector', selector=selector, options=options)
    async def waitForTimeout(self, milliseconds): return await self._command('waitForTimeout', milliseconds=milliseconds)
    async def title(self): return await self._command('title')
    async def textContent(self, selector): return await self._command('textContent', selector=selector)
    async def innerText(self, selector): return await self._command('innerText', selector=selector)
    async def getAttribute(self, selector, name): return await self._command('getAttribute', selector=selector, name=name)
    async def content(self): return await self._command('content')
    async def url(self): return await self._command('url')
    async def evaluate(self, expression): return await self._command('evaluate', expression=expression)
    class Keyboard:
        def __init__(self, page): self.page = page
        async def press(self, key): return await self.page._command('press', key=key)
    class Mouse:
        def __init__(self, page): self.page = page
        async def wheel(self, x, y): return await self.page._command('scroll', x=x, y=y)

class Browser:
    def __init__(self, page, version=None): self._page=page; self._version=version
    def version(self): return self._version

class BrowserContext:
    def __init__(self, page, context_id, version=None): self._page=page; self.id=context_id; self._version=version
    async def cookies(self, urls=None): return await self._page._command('context.cookies',urls=urls)
    async def addCookies(self, cookies): return await self._page._command('context.addCookies',cookies=cookies)
    async def addInitScript(self, expression): return await self._page._command('context.addInitScript',expression=expression)
    async def clearCookies(self, options=None): return await self._page._command('context.clearCookies',options=options)
    def browser(self): return Browser(self._page,self._version)

class Bridge:
    def __init__(self, hooks):
        self.hooks = hooks
        self.session = _native.HookSession(list(hooks))
        self.pending = set()
        self.pump = asyncio.create_task(self._pump())
    async def _pump(self):
        while (raw := await self.session.next_json()) is not None:
            task = asyncio.create_task(self._dispatch(json.loads(raw)))
            self.pending.add(task)
            task.add_done_callback(self.pending.discard)
    async def _dispatch(self, event):
        payload = event['payload']
        page=Page(self.session,event['id'])
        version=payload.get('browser',{}).get('version')
        if payload.get('browser'): payload['browser']=Browser(page,version)
        if payload.get('context'):
            context=BrowserContext(page,payload['context']['id'],version)
            payload['context']=context
            page.context=lambda: context
        if event['hasPage']:
            payload['page'] = page
        try:
            await self.hooks[event['name']](payload)
        except Exception:
            warnings.warn(f"Crawler hook failed ({event['name']}); continuing", RuntimeWarning)
        finally:
            payload = {key: value for key, value in payload.items() if key not in ('page','context','browser')}
            try:
                self.session.complete(event['id'], json.dumps(payload))
            except (TypeError, ValueError):
                self.session.complete(event['id'], '{}')
    async def close(self):
        self.session.close()
        await self.pump
        for task in list(self.pending): task.cancel()
        if self.pending: await asyncio.gather(*list(self.pending), return_exceptions=True)

def startBridge(source, scorers=None, estimator=None, extract=None):
    hooks = mergeHooks(source) or {}
    if scorers:
        async def score_urls(payload):
            import math
            try:
                rows = []
                for url in payload['urls']:
                    values = []
                    for scorer in scorers:
                        method = scorer.get('score') if isinstance(scorer, dict) else scorer.score
                        value = method(url)
                        if isinstance(value, bool) or not isinstance(value, (float, int)) or not math.isfinite(value):
                            raise TypeError('URL scorers must return finite numbers')
                        values.append(value)
                    rows.append(values)
                payload['scores'] = rows
            except Exception as error:
                payload['error'] = str(error)
        hooks['scoreUrls'] = score_urls
    if estimator is not None:
        if not callable(estimator): raise TypeError('Chunk estimator must be callable')
        async def estimate_chunks(payload):
            try: payload['estimates'] = [estimator(chunk['content']) for chunk in payload['chunks']]
            except Exception as error: payload['error'] = str(error)
        hooks['estimateChunks'] = estimate_chunks
    if extract is not None:
        async def run_extract(payload):
            try:
                output = extract(payload['args'])
                if inspect.isawaitable(output): output = await output
                payload['output'] = output
            except Exception as error: payload['error'] = str(error)
        hooks['extract'] = run_extract
    return Bridge(hooks) if hooks else None
