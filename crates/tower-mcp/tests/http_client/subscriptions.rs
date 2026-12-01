//! Tracked legacy resource subscriptions and their replay (#1731).

use super::*;
use tower_mcp::protocol::McpRequest;
use tower_mcp::router::RouterRequest;

const A: &str = "file:///a";
const B: &str = "file:///b";
const C: &str = "file:///c";
const MISSING: &str = "file:///missing";

fn subscribable_router() -> McpRouter {
    [A, B, C].into_iter().fold(
        McpRouter::new().server_info("subs", "1.0.0"),
        |router, uri| router.resource(ResourceBuilder::new(uri).name(uri).text("x")),
    )
}

struct Server {
    url: String,
    router: McpRouter,
    handle: tower_mcp::transport::http::SessionHandle,
    /// URIs of every `resources/subscribe` the server received.
    subscribes: Arc<Mutex<Vec<String>>>,
    _task: tokio::task::JoinHandle<()>,
}

async fn serve() -> Server {
    let router = subscribable_router();
    let subscribes = Arc::new(Mutex::new(Vec::new()));
    let seen = subscribes.clone();
    let record = tower::util::MapRequestLayer::new(move |request: RouterRequest| {
        if let McpRequest::SubscribeResource(params) = &request.inner {
            seen.lock().unwrap().push(params.uri.clone());
        }
        request
    });
    let (axum_router, handle) = HttpTransport::new(router.clone())
        .disable_origin_validation()
        .layer(record)
        .into_router_with_handle();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let task = tokio::spawn(async move {
        axum::serve(listener, axum_router).await.unwrap();
    });
    Server {
        url,
        router,
        handle,
        subscribes,
        _task: task,
    }
}

async fn connect(transport: HttpClientTransport) -> McpClient {
    let client = McpClient::connect(transport).await.unwrap();
    client.initialize("subs-test", "1.0.0").await.unwrap();
    client
}

fn uris(list: &[&str]) -> Vec<String> {
    list.iter().map(|uri| uri.to_string()).collect()
}

#[tokio::test]
async fn acknowledged_subscriptions_are_tracked_per_connection() {
    let server = serve().await;
    let first = connect(HttpClientTransport::new(&server.url)).await;
    let second = connect(HttpClientTransport::new(&server.url)).await;

    first.subscribe_resource(B).await.unwrap();
    first.subscribe_resource(A).await.unwrap();
    assert!(first.subscribe_resource(MISSING).await.is_err());
    assert_eq!(
        first.subscriptions(),
        uris(&[A, B]),
        "sorted, rejection left out"
    );
    assert!(
        second.subscriptions().is_empty(),
        "clients do not share state"
    );

    first.unsubscribe_resource(A).await.unwrap();
    assert_eq!(first.subscriptions(), uris(&[B]));
}

#[tokio::test]
async fn a_restore_reports_a_rejection_and_restores_the_rest() {
    let server = serve().await;
    let client = connect(HttpClientTransport::new(&server.url)).await;

    let report = client
        .restore_subscriptions(&uris(&[A, MISSING, B]))
        .await
        .unwrap();

    assert_eq!(report.restored, uris(&[A, B]));
    assert_eq!(report.rejected.len(), 1);
    assert_eq!(report.rejected[0].uri, MISSING);
    assert!(!report.is_complete());
    assert_eq!(client.subscriptions(), uris(&[A, B]));
    assert_eq!(*server.subscribes.lock().unwrap(), uris(&[A, MISSING, B]));
}

#[tokio::test]
async fn a_restore_that_loses_its_session_is_an_error() {
    let server = serve().await;
    let client = connect(HttpClientTransport::new(&server.url).disable_session_recovery()).await;
    client.subscribe_resource(A).await.unwrap();

    let session = server.handle.list_sessions().await.remove(0).id;
    assert!(server.handle.terminate_session(&session).await);

    let error = client
        .restore_subscriptions(&uris(&[B, C]))
        .await
        .expect_err("a lost session ends the replay");
    assert!(error.is_session_lost(), "{error:?}");
    assert_eq!(client.subscriptions(), uris(&[A]));
}

/// The acceptance case from #1731: a legacy session expiry is recovered in
/// place, and the new session is subscribed to every tracked URI. One the
/// new session rejects is dropped without failing the recovery.
#[tokio::test]
async fn session_recovery_replays_tracked_subscriptions() {
    let server = serve().await;
    let client = connect(HttpClientTransport::new(&server.url)).await;
    for uri in [A, B, C] {
        client.subscribe_resource(uri).await.unwrap();
    }

    let forgotten = server.handle.list_sessions().await.remove(0).id;
    assert!(server.handle.terminate_session(&forgotten).await);
    server.subscribes.lock().unwrap().clear();
    server.router.disable_resource(C);

    // The first request on the forgotten session gets a 404 and waits for
    // the recovery, replay included.
    client.list_resources().await.unwrap();

    let sessions = server.handle.list_sessions().await;
    assert_eq!(sessions.len(), 1);
    assert_ne!(
        sessions[0].id, forgotten,
        "recovery must start a new session"
    );
    assert_eq!(
        *server.subscribes.lock().unwrap(),
        uris(&[A, B, C]),
        "the new session must receive resources/subscribe for each tracked URI"
    );
    assert_eq!(
        client.subscriptions(),
        uris(&[A, B]),
        "a URI the new session rejected is no longer tracked"
    );
}
