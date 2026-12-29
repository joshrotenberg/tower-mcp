use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use async_trait::async_trait;
use tokio::sync::Notify;

use super::*;
use crate::client::{ChannelTransport, ClientTransport};
use crate::protocol::CallToolResult;
use crate::{McpRouter, ResourceBuilder, ToolBuilder};

const RESOURCE: &str = "file:///watched";

/// A connection the test can cut. After the cut, `recv` reports the
/// transport closed and `send` fails, as when a stdio child exits.
#[derive(Default)]
struct Cut {
    dead: AtomicBool,
    wake: Notify,
}

impl Cut {
    fn cut(&self) {
        self.dead.store(true, Ordering::Release);
        self.wake.notify_one();
    }
}

struct Killable {
    inner: ChannelTransport,
    cut: Arc<Cut>,
}

#[async_trait]
impl ClientTransport for Killable {
    async fn send(&mut self, message: &str) -> Result<()> {
        if self.cut.dead.load(Ordering::Acquire) {
            return Err(Error::Transport("connection cut".into()));
        }
        self.inner.send(message).await
    }

    async fn recv(&mut self) -> Result<Option<String>> {
        if self.cut.dead.load(Ordering::Acquire) {
            return Ok(None);
        }
        tokio::select! {
            _ = self.cut.wake.notified() => Ok(None),
            message = self.inner.recv() => message,
        }
    }

    fn has_pending_session_failure(&self) -> bool {
        self.inner.has_pending_session_failure()
    }

    fn is_connected(&self) -> bool {
        !self.cut.dead.load(Ordering::Acquire) && self.inner.is_connected()
    }

    async fn close(&mut self) -> Result<()> {
        self.inner.close().await
    }
}

/// Server state shared by every connection the factory builds.
struct World {
    builds: AtomicUsize,
    cuts: StdMutex<Vec<Arc<Cut>>>,
    /// Times the `slow` tool started.
    slow_runs: AtomicUsize,
    slow_started: Notify,
    slow_release: watch::Sender<bool>,
}

impl Default for World {
    fn default() -> Self {
        Self {
            builds: AtomicUsize::default(),
            cuts: StdMutex::default(),
            slow_runs: AtomicUsize::default(),
            slow_started: Notify::new(),
            slow_release: watch::channel(false).0,
        }
    }
}

impl World {
    fn cut_current(&self) {
        self.cuts.lock().unwrap().last().unwrap().cut();
    }

    /// Cut the current connection and wait for its client to notice, so the
    /// next request fails before it is written.
    async fn cut_and_settle(&self, client: &ReconnectingClient) {
        let current = client.client();
        self.cut_current();
        tokio::time::timeout(Duration::from_secs(5), async {
            while current.is_connected() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the client noticed the cut");
    }

    fn router(self: &Arc<Self>) -> McpRouter {
        let world = self.clone();
        let slow = ToolBuilder::new("slow")
            .description("Runs until released")
            .no_params_handler(move || {
                let world = world.clone();
                async move {
                    world.slow_runs.fetch_add(1, Ordering::SeqCst);
                    world.slow_started.notify_one();
                    let mut release = world.slow_release.subscribe();
                    let _ = release.wait_for(|released| *released).await;
                    Ok(CallToolResult::text("done"))
                }
            })
            .build();
        McpRouter::new()
            .server_info("reconnecting", "1.0.0")
            .tool(slow)
            .resource(ResourceBuilder::new(RESOURCE).name("watched").text("x"))
    }

    fn builder(self: &Arc<Self>) -> ReconnectingClientBuilder {
        let world = self.clone();
        ReconnectingClient::builder(move || {
            let world = world.clone();
            async move {
                world.builds.fetch_add(1, Ordering::SeqCst);
                let cut = Arc::new(Cut::default());
                world.cuts.lock().unwrap().push(cut.clone());
                let transport = Killable {
                    inner: ChannelTransport::new(world.router()),
                    cut,
                };
                let client = McpClient::connect(transport).await?;
                client.initialize("reconnecting-test", "1.0.0").await?;
                Ok(client)
            }
        })
    }
}

async fn list_tools(client: Arc<McpClient>) -> Result<usize> {
    Ok(client.list_tools().await?.tools.len())
}

#[tokio::test]
async fn an_unsent_request_is_retried_on_a_rebuilt_client() {
    let world = Arc::new(World::default());
    let client = world.builder().connect().await.unwrap();
    world.cut_and_settle(&client).await;

    let first = client.client();
    let error = list_tools(first.clone()).await.unwrap_err();
    assert_eq!(error.delivery(), Some(Delivery::NotSent), "{error:?}");

    assert_eq!(client.call(list_tools).await.unwrap(), 1);
    assert_eq!(world.builds.load(Ordering::SeqCst), 2);
    assert_eq!(client.generation(), 1);
    assert!(!Arc::ptr_eq(&first, &client.client()));
}

#[tokio::test]
async fn an_unknown_outcome_is_not_replayed_but_the_client_is_rebuilt() {
    let world = Arc::new(World::default());
    let client = world.builder().connect().await.unwrap();

    let call = tokio::spawn({
        let client = client.clone();
        async move {
            client
                .call(|client| async move { client.call_tool("slow", serde_json::json!({})).await })
                .await
        }
    });
    world.slow_started.notified().await;
    world.cut_current();

    let error = call.await.unwrap().unwrap_err();
    assert_eq!(error.delivery(), Some(Delivery::Unknown), "{error:?}");
    assert_eq!(world.slow_runs.load(Ordering::SeqCst), 1, "never replayed");
    assert_eq!(client.generation(), 1, "rebuilt for the next call");
    assert_eq!(client.call(list_tools).await.unwrap(), 1);
}

#[tokio::test]
async fn an_idempotent_call_replays_an_unknown_outcome() {
    let world = Arc::new(World::default());
    let client = world.builder().connect().await.unwrap();

    let call = tokio::spawn({
        let client = client.clone();
        async move {
            client
                .call_idempotent(|client| async move {
                    client.call_tool("slow", serde_json::json!({})).await
                })
                .await
        }
    });
    world.slow_started.notified().await;
    world.cut_current();
    world.slow_started.notified().await;
    world.slow_release.send_replace(true);

    let result = call.await.unwrap().unwrap();
    assert_eq!(result.all_text(), "done");
    assert_eq!(world.slow_runs.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn concurrent_callers_share_one_rebuild() {
    let world = Arc::new(World::default());
    let client = world.builder().connect().await.unwrap();
    world.cut_and_settle(&client).await;

    let calls: Vec<_> = (0..8)
        .map(|_| {
            let client = client.clone();
            tokio::spawn(async move { client.call(list_tools).await })
        })
        .collect();
    for call in calls {
        assert_eq!(call.await.unwrap().unwrap(), 1);
    }
    assert_eq!(world.builds.load(Ordering::SeqCst), 2, "one rebuild");
    assert_eq!(client.generation(), 1);
}

#[tokio::test]
async fn the_hook_runs_before_the_new_client_is_visible() {
    let world = Arc::new(World::default());
    let handle: Arc<std::sync::OnceLock<ReconnectingClient>> = Arc::default();
    let observed = Arc::new(StdMutex::new(None));
    let client = world
        .builder()
        .before_publish({
            let handle = handle.clone();
            let observed = observed.clone();
            move |fresh| {
                let handle = handle.clone();
                let observed = observed.clone();
                async move {
                    let client = handle.get().unwrap();
                    *observed.lock().unwrap() = Some((
                        client.generation(),
                        Arc::ptr_eq(&client.client(), &fresh),
                        fresh.subscriptions(),
                    ));
                    Ok(())
                }
            }
        })
        .connect()
        .await
        .unwrap();
    handle.set(client.clone()).unwrap();
    client.client().subscribe_resource(RESOURCE).await.unwrap();
    let mut generations = client.subscribe_generation();

    world.cut_and_settle(&client).await;
    client.call(list_tools).await.unwrap();

    let (generation, published, subscriptions) = observed.lock().unwrap().take().unwrap();
    assert_eq!(generation, 0, "the hook ran before the generation moved");
    assert!(!published, "the hook ran before the client was published");
    assert_eq!(
        subscriptions,
        [RESOURCE],
        "subscriptions were restored before the hook"
    );
    assert!(generations.has_changed().unwrap());
    assert_eq!(*generations.borrow_and_update(), 1);
    assert_eq!(client.client().subscriptions(), [RESOURCE]);
}

#[tokio::test]
async fn a_failed_hook_keeps_the_old_client() {
    let world = Arc::new(World::default());
    let client = world
        .builder()
        .before_publish(|_| async { Err(Error::Transport("not ready".into())) })
        .connect()
        .await
        .unwrap();
    let first = client.client();
    world.cut_and_settle(&client).await;

    let error = client.call(list_tools).await.unwrap_err();
    assert_eq!(
        error.delivery(),
        Some(Delivery::NotSent),
        "the caller's error"
    );
    assert_eq!(client.generation(), 0);
    assert!(Arc::ptr_eq(&first, &client.client()));
    assert_eq!(world.builds.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn subscriptions_can_be_left_behind() {
    let world = Arc::new(World::default());
    let client = world
        .builder()
        .restore_subscriptions(false)
        .connect()
        .await
        .unwrap();
    client.client().subscribe_resource(RESOURCE).await.unwrap();
    world.cut_and_settle(&client).await;

    client.call(list_tools).await.unwrap();
    assert!(client.client().subscriptions().is_empty());
}

#[test]
fn replay_safety_follows_delivery() {
    use crate::error::JsonRpcError;

    let status = |delivery, status| {
        Error::JsonRpc(JsonRpcError::internal_error("http").with_delivery(delivery, Some(status)))
    };
    assert!(replay_safe(&Error::SessionExpired));
    assert!(replay_safe(&status(Delivery::Rejected, 404)));
    assert!(replay_safe(&status(Delivery::Rejected, 503)));
    assert!(is_transient(&status(Delivery::Rejected, 429)));
    assert!(!replay_safe(&status(Delivery::Rejected, 400)));
    assert!(!replay_safe(&status(Delivery::Unknown, 502)));
    assert!(!replay_safe(&Error::JsonRpc(JsonRpcError::invalid_params(
        "bad"
    ))));
}
