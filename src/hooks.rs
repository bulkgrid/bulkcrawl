//! Callback transport only. Pages and crawl orchestration stay in Rust.
use anyhow::{Result, anyhow, ensure};
use chromiumoxide::{Browser, Page};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::sync::{mpsc, oneshot, watch};

pub const NAMES: [&str; 10] = [
    "onBrowserCreated",
    "onContextCreated",
    "onPageCreated",
    "onExecutionStarted",
    "beforeGoto",
    "afterGoto",
    "beforeRetrieveHtml",
    "beforeReturnResult",
    "onExecutionEnded",
    "onError",
];
struct ScopeCommand {
    input: Value,
    reply: oneshot::Sender<Result<Value>>,
}
struct Pending {
    active: watch::Sender<()>,
    commands: Option<mpsc::Sender<ScopeCommand>>,
    context: Option<String>,
    page: Option<Page>,
    timeout: u64,
    reply: oneshot::Sender<Value>,
}
pub struct HookSession {
    names: HashSet<String>,
    next: AtomicU64,
    sender: mpsc::Sender<Value>,
    receiver: tokio::sync::Mutex<mpsc::Receiver<Value>>,
    pending: Mutex<HashMap<String, Pending>>,
    stop: watch::Sender<bool>,
    contexts: Mutex<HashMap<String, String>>,
    browser_version: Mutex<Option<String>>,
    init_scripts: Mutex<HashMap<String, Vec<String>>>,
}
pub struct PageScope {
    hub: Arc<HookSession>,
    id: String,
}
impl Drop for PageScope {
    fn drop(&mut self) {
        self.hub.contexts.lock().unwrap().remove(&self.id);
    }
}
pub struct ContextScope {
    hub: Arc<HookSession>,
    id: String,
}
impl Drop for ContextScope {
    fn drop(&mut self) {
        self.hub.init_scripts.lock().unwrap().remove(&self.id);
    }
}
struct Slot<'a> {
    hub: &'a HookSession,
    id: String,
}
impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.hub.pending.lock().unwrap().remove(&self.id);
    }
}
impl HookSession {
    pub fn new(names: Vec<String>) -> Result<Arc<Self>> {
        ensure!(
            names.iter().all(|n| NAMES.contains(&n.as_str())
                || n == "scoreUrls"
                || n == "estimateChunks"
                || n == "extract"),
            "Unknown hook name"
        );
        let (sender, receiver) = mpsc::channel(32);
        let (stop, _) = watch::channel(false);
        Ok(Arc::new(Self {
            contexts: Mutex::new(HashMap::new()),
            browser_version: Mutex::new(None),
            init_scripts: Mutex::new(HashMap::new()),
            names: names.into_iter().collect(),
            next: AtomicU64::new(1),
            sender,
            receiver: tokio::sync::Mutex::new(receiver),
            pending: Mutex::new(HashMap::new()),
            stop,
        }))
    }
    pub async fn fire(
        &self,
        name: &str,
        page: Option<&Page>,
        payload: Value,
        timeout: u64,
    ) -> Value {
        self.fire_scoped(name, page, None, None, payload, timeout)
            .await
    }
    pub async fn fire_scoped(
        &self,
        name: &str,
        page: Option<&Page>,
        browser: Option<&Browser>,
        context: Option<&str>,
        mut payload: Value,
        timeout: u64,
    ) -> Value {
        let context = context.map(str::to_owned).or_else(|| {
            page.and_then(|p| {
                self.contexts
                    .lock()
                    .unwrap()
                    .get(p.target_id().as_ref())
                    .cloned()
            })
        });

        if let Some(context) = &context {
            payload["context"] = json!({"id":context});
        }
        if (browser.is_some() || context.is_some())
            && let Some(version) = self.browser_version.lock().unwrap().clone()
        {
            payload["browser"] = json!({"backend":"chromiumoxide","version":version});
        }
        let (commands, mut requests) = mpsc::channel::<ScopeCommand>(16);
        if !self.names.contains(name) || *self.stop.borrow() {
            return payload;
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed).to_string();
        let (reply, result) = oneshot::channel();
        self.pending.lock().unwrap().insert(
            id.clone(),
            Pending {
                active: watch::channel(()).0,
                commands: browser.map(|_| commands),
                context: context.clone(),
                page: page.cloned(),
                timeout,
                reply,
            },
        );
        let _slot = Slot {
            hub: self,
            id: id.clone(),
        };
        let event = json!({"id":id,"name":name,"hasPage":page.is_some(),"payload":payload});
        let mut stop = self.stop.subscribe();
        let work = async {
            self.sender.send(event).await.ok()?;
            let mut result = result;
            loop {
                tokio::select! {
                    value=&mut result=>return value.ok(),
                    Some(request)=requests.recv(), if browser.is_some()=>{
                        let value=crate::hook_browser::command(browser,page,context.as_deref(),&request.input).await;
                        let _=request.reply.send(value);
                    }
                }
            }
        };
        // A dropped/expired crawl revokes its page lease even if a callback hangs.
        if let Ok(Some(value)) =
            tokio::time::timeout(std::time::Duration::from_millis(timeout), async {
                tokio::select! { biased; _=stop.wait_for(|v|*v)=>None, v=work=>v }
            })
            .await
        {
            payload = value;
        }
        payload
    }
    pub async fn next_json(&self) -> Result<Option<String>> {
        let mut stop = self.stop.subscribe();
        let mut receiver = self.receiver.lock().await;
        loop {
            let value = tokio::select! { biased; _=stop.wait_for(|v|*v)=>return Ok(None), value=receiver.recv()=>value };
            let Some(value) = value else {
                return Ok(None);
            };
            if self
                .pending
                .lock()
                .unwrap()
                .contains_key(value["id"].as_str().unwrap_or(""))
            {
                return Ok(Some(serde_json::to_string(&value)?));
            }
        }
    }
    pub fn complete(&self, id: &str, value: &str) -> Result<()> {
        let value = serde_json::from_str(value)?;
        if let Some(slot) = self.pending.lock().unwrap().remove(id) {
            let _ = slot.reply.send(value);
        }
        Ok(())
    }
    pub async fn command(&self, id: &str, input: &str) -> Result<String> {
        let input: Value = serde_json::from_str(input)?;
        let (page, timeout, commands, context, mut active) = {
            let pending = self.pending.lock().unwrap();
            let slot = pending
                .get(id)
                .ok_or_else(|| anyhow!("Hook page is no longer active"))?;
            (
                slot.page.clone(),
                slot.timeout,
                slot.commands.clone(),
                slot.context.clone(),
                slot.active.subscribe(),
            )
        };
        let mut stop = self.stop.subscribe();
        let work = async {
            if input["method"] == "context.addInitScript" {
                let context = context
                    .as_deref()
                    .ok_or_else(|| anyhow!("This hook has no browser context"))?;
                let script = input["expression"]
                    .as_str()
                    .ok_or_else(|| anyhow!("expression is required"))?
                    .to_owned();
                self.init_scripts
                    .lock()
                    .unwrap()
                    .entry(context.into())
                    .or_default()
                    .push(script.clone());
                if let Some(page) = &page {
                    page.execute(chromiumoxide::cdp::browser_protocol::page::AddScriptToEvaluateOnNewDocumentParams::new(script)).await?;
                }
                return Ok(Value::Null);
            }
            if input["method"]
                .as_str()
                .is_some_and(|m| m.starts_with("browser.") || m.starts_with("context."))
            {
                if let Some(commands) = commands {
                    let (reply, result) = oneshot::channel();
                    commands
                        .send(ScopeCommand { input, reply })
                        .await
                        .map_err(|_| anyhow!("Hook scope is closed"))?;
                    return result.await.map_err(|_| anyhow!("Hook scope is closed"))?;
                }
                return crate::hook_browser::command(
                    None,
                    page.as_ref(),
                    context.as_deref(),
                    &input,
                )
                .await;
            }
            crate::actions::command(
                page.as_ref()
                    .ok_or_else(|| anyhow!("This hook has no page"))?,
                &input,
                timeout,
            )
            .await
        };
        let value = tokio::select! {
            biased;
            _=stop.wait_for(|v|*v)=>return Err(anyhow!("Hook session is closed")),
            _=active.changed()=>return Err(anyhow!("Hook page is no longer active")),
            value=tokio::time::timeout(std::time::Duration::from_millis(timeout),work)=>value.map_err(|_|anyhow!("Hook page command timed out"))??,
        };
        Ok(serde_json::to_string(&value)?)
    }
    pub fn scope_context(self: &Arc<Self>, context: &str) -> ContextScope {
        self.init_scripts
            .lock()
            .unwrap()
            .insert(context.into(), vec![]);
        ContextScope {
            hub: self.clone(),
            id: context.into(),
        }
    }
    pub async fn prepare_page(&self, page: &Page, context: &str) -> Result<()> {
        let scripts = self
            .init_scripts
            .lock()
            .unwrap()
            .get(context)
            .cloned()
            .unwrap_or_default();
        for script in scripts {
            page.execute(chromiumoxide::cdp::browser_protocol::page::AddScriptToEvaluateOnNewDocumentParams::new(script)).await?;
        }
        Ok(())
    }
    pub async fn prime_browser(&self, browser: &Browser) -> Result<()> {
        let product = browser.version().await?.product;
        *self.browser_version.lock().unwrap() = Some(
            product
                .split_once('/')
                .map(|(_, v)| v)
                .unwrap_or(&product)
                .to_owned(),
        );
        Ok(())
    }
    pub fn scope_page(self: &Arc<Self>, page: &Page, context: &str) -> PageScope {
        let id = page.target_id().as_ref().to_owned();
        self.contexts
            .lock()
            .unwrap()
            .insert(id.clone(), context.into());
        PageScope {
            hub: self.clone(),
            id,
        }
    }
    pub fn has_hook(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    pub fn close(&self) {
        self.stop.send_replace(true);
        self.pending.lock().unwrap().clear();
    }
}

pub async fn fire_scoped(
    hub: Option<&Arc<HookSession>>,
    name: &str,
    page: Option<&Page>,
    browser: &Browser,
    context: Option<&str>,
    payload: Value,
    timeout: u64,
) -> Value {
    match hub {
        Some(hub) => {
            hub.fire_scoped(name, page, Some(browser), context, payload, timeout)
                .await
        }
        None => payload,
    }
}

pub async fn fire(
    hub: Option<&Arc<HookSession>>,
    name: &str,
    page: Option<&Page>,
    payload: Value,
    timeout: u64,
) -> Value {
    match hub {
        Some(hub) => hub.fire(name, page, payload, timeout).await,
        None => payload,
    }
}

/// Carry the current options through each lifecycle callback, never a stale snapshot.
pub(crate) async fn fire_with_options(
    hub: Option<&Arc<HookSession>>,
    name: &str,
    page: Option<&Page>,
    mut payload: Value,
    options: &mut crate::CrawlOptions,
) -> Value {
    payload["options"] = serde_json::to_value(&*options).expect("serializable crawl options");
    let patched = fire(hub, name, page, payload, options.timeout).await;
    *options = patched_options(options, &patched);
    patched
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn callbacks_acknowledge_mutations_and_close_releases_waiters() {
        let hub = HookSession::new(vec!["beforeReturnResult".into()]).unwrap();
        let worker = hub.clone();
        let job = tokio::spawn(async move {
            worker
                .fire(
                    "beforeReturnResult",
                    None,
                    json!({"result":{"content":"old"}}),
                    1000,
                )
                .await
        });
        let event: Value = serde_json::from_str(&hub.next_json().await.unwrap().unwrap()).unwrap();
        hub.complete(
            event["id"].as_str().unwrap(),
            r#"{"result":{"content":"new"}}"#,
        )
        .unwrap();
        assert_eq!(job.await.unwrap()["result"]["content"], "new");
        assert!(
            hub.command(event["id"].as_str().unwrap(), "{}")
                .await
                .is_err()
        );
        hub.close();
        assert!(hub.next_json().await.unwrap().is_none());
    }
    #[tokio::test]
    async fn init_scripts_are_scoped_to_native_context_and_released() {
        let hub = HookSession::new(vec!["onContextCreated".into()]).unwrap();
        let context = hub.scope_context("native-context");
        let worker = hub.clone();
        let firing = tokio::spawn(async move {
            worker
                .fire_scoped(
                    "onContextCreated",
                    None,
                    None,
                    Some("native-context"),
                    json!({}),
                    1000,
                )
                .await
        });
        let event: Value = serde_json::from_str(&hub.next_json().await.unwrap().unwrap()).unwrap();
        let id = event["id"].as_str().unwrap();
        hub.command(id,r#"{"method":"context.addInitScript","expression":"window.fixture=true","context":"wrong-context"}"#).await.unwrap();
        assert_eq!(
            hub.init_scripts
                .lock()
                .unwrap()
                .get("native-context")
                .unwrap(),
            &vec!["window.fixture=true".to_owned()]
        );
        assert!(
            !hub.init_scripts
                .lock()
                .unwrap()
                .contains_key("wrong-context")
        );
        hub.complete(id, "{}").unwrap();
        firing.await.unwrap();
        drop(context);
        assert!(hub.init_scripts.lock().unwrap().is_empty());
    }
    #[tokio::test]
    async fn finishing_a_hook_revokes_inflight_context_commands() {
        let hub = HookSession::new(vec!["onContextCreated".into()]).unwrap();
        let worker = hub.clone();
        let firing =
            tokio::spawn(
                async move { worker.fire("onContextCreated", None, json!({}), 1000).await },
            );
        let event: Value = serde_json::from_str(&hub.next_json().await.unwrap().unwrap()).unwrap();
        let id = event["id"].as_str().unwrap().to_owned();
        let (sender, mut receiver) = mpsc::channel(1);
        hub.pending.lock().unwrap().get_mut(&id).unwrap().commands = Some(sender);
        let worker = hub.clone();
        let command_id = id.clone();
        let command = tokio::spawn(async move {
            worker
                .command(&command_id, r#"{"method":"browser.version"}"#)
                .await
        });
        let _unfinished_request = receiver.recv().await.unwrap();
        hub.complete(&id, "{}").unwrap();
        firing.await.unwrap();
        let error = tokio::time::timeout(std::time::Duration::from_millis(100), command)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err();
        assert!(error.to_string().contains("no longer active"));
    }
    #[tokio::test]
    async fn cancelled_events_revoke_pending_leases() {
        let hub = HookSession::new(vec!["beforeGoto".into()]).unwrap();
        let worker = hub.clone();
        let job =
            tokio::spawn(async move { worker.fire("beforeGoto", None, json!({}), 10000).await });
        hub.next_json().await.unwrap();
        job.abort();
        let _ = job.await;
        assert!(hub.pending.lock().unwrap().is_empty());
        hub.close();
    }
}

/// Apply validated option edits while keeping native client/session identity private.
pub(crate) fn patched_options(
    original: &crate::CrawlOptions,
    payload: &Value,
) -> crate::CrawlOptions {
    let Some(value) = payload.get("options") else {
        return original.clone();
    };
    let Ok(mut next) = serde_json::from_value::<crate::CrawlOptions>(value.clone()) else {
        return original.clone();
    };
    if crate::validate_options(&next).is_err() {
        return original.clone();
    }
    next.client_id = original.client_id;
    // Browser launch/protocol mode cannot change after the page is created.
    next.stealth = original.stealth;
    // Transport and robots enforcement belong to the owning crawl. They must
    // survive the public JSON hook round-trip and cannot be weakened mid-page.
    next.network_policy = original.network_policy;
    next.transport_proxy = original.transport_proxy.clone();
    next.request_rules = original.request_rules.clone();
    next.respect_robots_txt = original.respect_robots_txt;
    next.crawl_delay_ms = original.crawl_delay_ms;
    next.pacing_min_ms = original.pacing_min_ms;
    next.pacing_max_ms = original.pacing_max_ms;
    next.memory = original.memory.clone();
    next.repository = original.repository.clone();
    next
}
#[cfg(test)]
mod option_tests {
    use super::*;
    #[tokio::test]
    async fn lifecycle_edits_reach_following_hooks_and_final_processing() {
        let names = [
            "onExecutionStarted",
            "beforeGoto",
            "afterGoto",
            "beforeRetrieveHtml",
            "beforeReturnResult",
            "onExecutionEnded",
        ];
        let hub = HookSession::new(names.iter().map(|name| (*name).into()).collect()).unwrap();
        let worker = hub.clone();
        let job = tokio::spawn(async move {
            let mut options: crate::CrawlOptions =
                serde_json::from_value(json!({"__clientId":9,"waitAfterLoad":0})).unwrap();
            for name in names {
                // Intentionally stale payload: the dispatcher must overwrite it.
                fire_with_options(
                    Some(&worker),
                    name,
                    None,
                    json!({"options":{"waitAfterLoad":999}}),
                    &mut options,
                )
                .await;
            }
            options
        });
        for (i, name) in names.iter().enumerate() {
            let event: Value =
                serde_json::from_str(&hub.next_json().await.unwrap().unwrap()).unwrap();
            assert_eq!(event["name"], *name);
            assert_eq!(event["payload"]["options"]["waitAfterLoad"], i as u64);
            let mut payload = event["payload"].clone();
            payload["options"]["waitAfterLoad"] = json!(i + 1);
            payload["options"]["__clientId"] = json!(99);
            hub.complete(event["id"].as_str().unwrap(), &payload.to_string())
                .unwrap();
        }
        let options = job.await.unwrap();
        assert_eq!(options.wait_after_load, names.len() as u64);
        assert_eq!(options.client_id, Some(9));
    }

    #[test]
    fn edits_are_validated_and_internal_identity_is_preserved() {
        let mut original: crate::CrawlOptions = serde_json::from_value(
            json!({"__clientId":9,"networkPolicy":"public","respectRobotsTxt":true}),
        )
        .unwrap();
        original.request_rules = Some(std::sync::Arc::new(
            bulkcrawl_core::robots::CrawlPolicy::new(true, 0),
        ));
        original.transport_proxy = Some(bulkcrawl_core::contract::WebCrawlerProxy {
            server: "http://127.0.0.1:1234".into(),
            username: None,
            password: None,
        });
        let updated = patched_options(
            &original,
            &json!({"options":{"waitUntil":"commit","headers":{"x-fixture":"edited"},"__clientId":99}}),
        );
        assert_eq!(updated.client_id, Some(9));
        assert_eq!(updated.wait_until.as_deref(), Some("commit"));
        assert_eq!(updated.headers["x-fixture"], "edited");
        assert_eq!(updated.network_policy, original.network_policy);
        assert!(updated.respect_robots_txt);
        assert!(std::sync::Arc::ptr_eq(
            updated.request_rules.as_ref().unwrap(),
            original.request_rules.as_ref().unwrap()
        ));
        assert_eq!(
            updated.transport_proxy.unwrap().server,
            "http://127.0.0.1:1234"
        );
        let invalid = patched_options(&original, &json!({"options":{"waitUntil":"invalid"}}));
        assert_eq!(invalid.wait_until, None);
    }
}
