const names = ['onBrowserCreated','onContextCreated','onPageCreated','onExecutionStarted','beforeGoto','afterGoto','beforeRetrieveHtml','beforeReturnResult','onExecutionEnded','onError'];
const registered = new Map();
function registerHook(name, handler) {
  if (!names.includes(name) || typeof handler !== 'function') throw new TypeError('Invalid hook registration');
  const set = registered.get(name) ?? new Set(); set.add(handler); registered.set(name,set);
  return () => { const current=registered.get(name); current?.delete(handler); if(current?.size===0)registered.delete(name); };
}
function registerHooks(hooks) { return names.filter(name=>hooks[name]).map(name=>registerHook(name,hooks[name])); }
function clearHooks() { registered.clear(); }
function getHookHandlers(name) { return [...(registered.get(name)??[])]; }
function mergeHooks(...sources) {
  const result={};
  for(const name of names) {
    const handlers=[...getHookHandlers(name),...sources.filter(Boolean).map(source=>source[name]).filter(Boolean)];
    if(handlers.some(handler=>typeof handler!=='function'))throw new TypeError('Hook must be a function');
    if(handlers.length)result[name]=async payload=>{for(const handler of handlers)await handler(payload);};
  }
  return Object.keys(result).length?result:undefined;
}
// Locators carry a selector, never a DOM snapshot or browser object.
function locator(command, selector, index) {
  const run = (op, args) => command({method:'locator', selector, index, op, ...args});
  return {
    nth(i) {
      if (!Number.isSafeInteger(i)) throw new TypeError('Invalid locator index');
      return locator(command, selector, i);
    },
    first:()=>locator(command, selector, 0),
    last:()=>locator(command, selector, -1),
    count:()=>run('count'),
    allTextContents:()=>run('allTextContents'),
    textContent:()=>run('textContent'),
    innerText:()=>run('innerText'),
    getAttribute:name=>run('getAttribute',{name}),
    isVisible:()=>run('isVisible'),
    waitFor:options=>run('waitFor',{options}),
    click:()=>run('click'),
    fill:text=>run('fill',{text}),
  };
}
function startBridge(native, source, scorers, estimator, extract) {
  const hooks=mergeHooks(source) ?? {};
  if(scorers?.length) {
    if(!Array.isArray(scorers) || scorers.some(scorer=>typeof scorer?.score!=='function'))throw new TypeError('urlScorers must expose score(url)');
    hooks.scoreUrls = payload => {
      try {
        payload.scores = payload.urls.map(url=>scorers.map(scorer=>{
          const value=scorer.score(url);
          if(typeof value!=='number' || !Number.isFinite(value))throw new TypeError('URL scorers must return finite numbers');
          return value;
        }));
      } catch(error) { payload.error=String(error?.message ?? error); }
    };
  }
  if(estimator !== undefined) {
    if(typeof estimator !== 'function')throw new TypeError('Chunk estimator must be a function');
    hooks.estimateChunks=payload=>{try {payload.estimates=payload.chunks.map(chunk=>estimator(chunk.content));}catch(error){payload.error=String(error?.message ?? error);}};
  }
  if(extract !== undefined) {
    hooks.extract=async payload=>{try{payload.output=await extract(payload.args);}catch(error){payload.error=String(error?.message ?? error);}};
  }
  if(!Object.keys(hooks).length)return null;
  const session=new native.HookSession(Object.keys(hooks));
  let closed=false;
  async function dispatch(event) {
    const payload=event.payload;
    const command=async input=>JSON.parse(await session.command(event.id,JSON.stringify(input)));
    const version=payload.browser?.version;
    const browser={backend:'chromiumoxide',version:()=>version};
    if(payload.browser)payload.browser=browser;
    if(payload.context)payload.context={id:payload.context.id,cookies:urls=>command({method:'context.cookies',urls}),addCookies:cookies=>command({method:'context.addCookies',cookies}),clearCookies:options=>command({method:'context.clearCookies',options:options&&Object.fromEntries(Object.entries(options).map(([key,value])=>[key,value instanceof RegExp?{pattern:value.source,flags:value.flags}:value]))}),addInitScript:(expression,arg)=>command({method:'context.addInitScript',expression:typeof expression==='function'?`(${expression.toString()})(${JSON.stringify(arg)??'undefined'})`:expression}),browser:()=>browser};
    if(event.hasPage)payload.page={
      locator:selector=>locator(command,selector),
      setExtraHTTPHeaders:headers=>command({method:'setExtraHTTPHeaders',headers}),
      setViewportSize:viewportSize=>command({method:'setViewportSize',viewportSize}),
      addInitScript:(expression,arg)=>command({method:'addInitScript',expression:typeof expression==='function'?`(${expression.toString()})(${JSON.stringify(arg)??'undefined'})`:expression}),
      goto:async(url,options)=>{const response=await command({method:'goto',url,options});return response===null?null:{url:()=>response.url,status:()=>response.status,ok:()=>response.status>=200&&response.status<300,headers:()=>response.headers};},
      waitForFunction:(expression,arg,options)=>command({method:'waitForFunction',expression:typeof expression==='function'?`(${expression.toString()})(${JSON.stringify(arg)??'undefined'})`:expression,options}),
      click:selector=>command({method:'click',selector}),
      fill:(selector,text)=>command({method:'fill',selector,text}),
      waitForSelector:(selector,options)=>command({method:'waitForSelector',selector,options}),
      waitForTimeout:milliseconds=>command({method:'waitForTimeout',milliseconds}),
      title:()=>command({method:'title'}),
      textContent:selector=>command({method:'textContent',selector}),
      innerText:selector=>command({method:'innerText',selector}),
      getAttribute:(selector,name)=>command({method:'getAttribute',selector,name}),
      content:()=>command({method:'content'}), url:()=>command({method:'url'}),
      evaluate:(expression,arg)=>command({method:'evaluate',expression:typeof expression==='function'?`(${expression.toString()})(${JSON.stringify(arg)??'undefined'})`:expression}),
      keyboard:{press:key=>command({method:'press',key})},
      mouse:{wheel:(x,y)=>command({method:'scroll',x,y})},
    };
    if(payload.page&&payload.context)payload.page.context=()=>payload.context;
    if(payload.error)payload.error=new Error(payload.error.message);
    try { await hooks[event.name](payload); }
    catch { console.warn(`Crawler hook failed (${event.name}); continuing`); }
    finally {
      // Page handles and functions never cross the wire. Response mutations
      // and validated option edits are applied by the native lifecycle.
      const result={...event.payload}; delete result.page;delete result.context;delete result.browser;if(!['scoreUrls','estimateChunks','extract'].includes(event.name))delete result.error;
      try { session.complete(event.id,JSON.stringify(result)); }
      catch { session.complete(event.id,'{}'); }
    }
  }
  const pump=(async()=>{
    while(!closed) {
      const raw=await session.nextJson();if(raw==null)break;
      // Separate pages may wait on independent asynchronous callbacks.
      void dispatch(JSON.parse(raw)).catch(()=>{});
    }
  })();
  pump.catch(()=>{session.close();});
  return {session,async close(){closed=true;session.close();await pump;}};
}
module.exports={registerHook,registerHooks,clearHooks,getHookHandlers,mergeHooks,startBridge};
