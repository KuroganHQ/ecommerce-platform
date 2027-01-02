//! SSRF-safe client (A21) against a local server: loopback is blocked unless allowlisted,
//! redirects are re-validated, bodies are capped.

use std::time::Duration;

use axum::Router;
use axum::extract::Path;
use axum::response::Redirect;
use axum::routing::get;
use platform::http::{FetchError, Limits, SafeClient};

async fn serve() -> u16 {
    let app = Router::new()
        .route("/small", get(|| async { "hello" }))
        .route("/big", get(|| async { "x".repeat(4096) }))
        .route(
            "/to/{target}",
            get(|Path(t): Path<String>| async move { Redirect::temporary(&t.replace('~', "/")) }),
        )
        .route(
            "/loop/{n}",
            get(|Path(n): Path<u32>| async move { Redirect::temporary(&format!("/loop/{}", n + 1)) }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    port
}

const LIMITS: Limits = Limits {
    max_bytes: 1024,
    timeout: Duration::from_secs(5),
};

#[tokio::test]
async fn loopback_is_blocked_by_default() {
    let port = serve().await;
    let client = SafeClient::new(Vec::<String>::new()).unwrap();
    for url in [
        format!("http://127.0.0.1:{port}/small"),
        format!("http://localhost:{port}/small"),
    ] {
        let err = client.get(&url, LIMITS).await.unwrap_err();
        assert!(matches!(err, FetchError::Blocked(_)), "{url}: {err:?}");
    }
}

#[tokio::test]
async fn allowlisted_hosts_are_fetched_within_limits() {
    let port = serve().await;
    let client = SafeClient::new(["localhost".to_owned()]).unwrap();
    let ok = client
        .get(&format!("http://localhost:{port}/small"), LIMITS)
        .await
        .unwrap();
    assert_eq!(ok.bytes, b"hello");
    let big = client
        .get(&format!("http://localhost:{port}/big"), LIMITS)
        .await
        .unwrap_err();
    assert!(matches!(big, FetchError::TooLarge(1024)), "{big:?}");
}

#[tokio::test]
async fn redirects_are_revalidated_and_bounded() {
    let port = serve().await;
    let client = SafeClient::new(["localhost".to_owned()]).unwrap();
    // localhost is allowed, but the redirect goes to a loopback IP literal: blocked.
    let target = format!("http:~~127.0.0.1:{port}~small");
    let err = client
        .get(&format!("http://localhost:{port}/to/{target}"), LIMITS)
        .await
        .unwrap_err();
    assert!(matches!(err, FetchError::Blocked(_)), "{err:?}");
    // A redirect to a non-http scheme.
    let err = client
        .get(
            &format!("http://localhost:{port}/to/file:~~~etc~passwd"),
            LIMITS,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            FetchError::InvalidUrl | FetchError::Request(_) | FetchError::Status(307)
        ),
        "{err:?}"
    );
    let err = client
        .get(&format!("http://localhost:{port}/loop/0"), LIMITS)
        .await
        .unwrap_err();
    assert!(matches!(err, FetchError::Request(_)), "{err:?}");
    // Within the limit (3 redirects) it follows.
    let ok = client
        .get(&format!("http://localhost:{port}/to/~small"), LIMITS)
        .await
        .unwrap();
    assert_eq!(ok.bytes, b"hello");
}

#[tokio::test]
async fn bad_urls_are_refused_before_any_request() {
    let client = SafeClient::new(Vec::<String>::new()).unwrap();
    for url in [
        "ftp://example.com/x",
        "https://user:pw@example.com/",
        "not a url",
    ] {
        let err = client.get(url, LIMITS).await.unwrap_err();
        assert!(matches!(err, FetchError::InvalidUrl), "{url}: {err:?}");
    }
}

type Seen = std::sync::Arc<std::sync::Mutex<Vec<(String, Option<String>)>>>;

/// A shop that wants a key; it notes what each request carried.
async fn keyed_shop() -> (u16, Seen) {
    use axum::http::{HeaderMap, StatusCode, Uri};
    let seen = Seen::default();
    let log = seen.clone();
    let app = Router::new().fallback(move |uri: Uri, headers: HeaderMap, body: String| {
        let key = headers
            .get("authorization")
            .map(|v| v.to_str().unwrap().to_owned());
        log.lock().unwrap().push((uri.to_string(), key));
        async move {
            let plain = HeaderMap::new();
            let with = |name: &'static str, value: &str| {
                let mut h = HeaderMap::new();
                h.insert(name, value.parse().unwrap());
                h
            };
            match uri.path() {
                "/shop/api/moved" => (StatusCode::FOUND, with("location", "/shop/api/echo"), body),
                "/shop/api/busy" => (
                    StatusCode::TOO_MANY_REQUESTS,
                    with("retry-after", "7"),
                    body,
                ),
                "/shop/api/busy-until" => (
                    StatusCode::SERVICE_UNAVAILABLE,
                    with("retry-after", "Wed, 21 Oct 2026 07:28:00 GMT"),
                    body,
                ),
                "/shop/api/big" => (StatusCode::OK, plain, "x".repeat(4096)),
                "/shop/api/slow" => {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    (StatusCode::OK, plain, body)
                }
                _ => (StatusCode::OK, with("x-wp-total", "3"), body),
            }
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (port, seen)
}

fn key() -> axum::http::HeaderMap {
    let mut h = axum::http::HeaderMap::new();
    h.insert("authorization", "Basic c2VjcmV0".parse().unwrap());
    h
}

#[tokio::test]
async fn a_key_is_sent_to_its_shop_and_the_answer_is_readable() {
    let (port, seen) = keyed_shop().await;
    let shop = SafeClient::new(["localhost".to_owned()])
        .unwrap()
        .keyed(&format!("http://localhost:{port}/shop"), key())
        .unwrap();
    let got = shop.get("api/echo?page=2", LIMITS).await.unwrap();
    assert_eq!((got.status, got.header("X-WP-Total")), (200, Some("3")));
    let sent = shop
        .post("api/echo", "application/json", b"{}".to_vec(), LIMITS)
        .await
        .unwrap();
    assert_eq!(sent.body, b"{}");
    let key = Some("Basic c2VjcmV0".to_owned());
    assert_eq!(
        *seen.lock().unwrap(),
        [
            ("/shop/api/echo?page=2".to_owned(), key.clone()),
            ("/shop/api/echo".to_owned(), key),
        ]
    );
}

#[tokio::test]
async fn a_redirect_is_an_answer_and_the_key_does_not_follow_it() {
    let (port, seen) = keyed_shop().await;
    let shop = SafeClient::new(["localhost".to_owned()])
        .unwrap()
        .keyed(&format!("http://localhost:{port}/shop/"), key())
        .unwrap();
    let moved = shop.get("api/moved", LIMITS).await.unwrap();
    assert_eq!(moved.status, 302);
    assert_eq!(moved.header("location"), Some("/shop/api/echo"));
    assert_eq!(seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_key_never_leaves_its_shop() {
    let (port, seen) = keyed_shop().await;
    let shop = SafeClient::new(["localhost".to_owned(), "127.0.0.1".to_owned()])
        .unwrap()
        .keyed(&format!("http://localhost:{port}/shop/"), key())
        .unwrap();
    for elsewhere in [
        format!("http://127.0.0.1:{port}/shop/api/echo"),
        format!("//127.0.0.1:{port}/shop/api/echo"),
        "http://localhost:1/shop/api/echo".to_owned(),
        "https://shop.example/shop/api/echo".to_owned(),
        "/other-shop/api".to_owned(),
        "../other-shop/api".to_owned(),
        "%2e%2e/other-shop/api".to_owned(),
    ] {
        let err = shop.get(&elsewhere, LIMITS).await.err().unwrap();
        assert!(
            matches!(err, FetchError::OtherOrigin),
            "{elsewhere}: {err:?}"
        );
    }
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_key_goes_only_to_a_public_https_address() {
    let strict = SafeClient::new(Vec::<String>::new()).unwrap();
    assert!(matches!(
        strict.keyed("http://shop.example/", key()),
        Err(FetchError::NotHttps)
    ));
    assert!(matches!(
        strict.keyed("https://10.0.0.1/", key()),
        Err(FetchError::Blocked(_))
    ));
    let shop = strict.keyed("https://localhost/", key()).unwrap();
    let err = shop.get("api", LIMITS).await.err().unwrap();
    assert!(matches!(err, FetchError::Blocked(_)), "{err:?}");
}

#[tokio::test]
async fn a_keyed_answer_has_a_size_and_a_time_limit() {
    let (port, _) = keyed_shop().await;
    let shop = SafeClient::new(["localhost".to_owned()])
        .unwrap()
        .keyed(&format!("http://localhost:{port}/shop/"), key())
        .unwrap();
    let big = shop.get("api/big", LIMITS).await.err().unwrap();
    assert!(matches!(big, FetchError::TooLarge(1024)), "{big:?}");
    let short = Limits {
        timeout: Duration::from_millis(200),
        ..LIMITS
    };
    let slow = shop.get("api/slow", short).await.err().unwrap();
    assert!(matches!(slow, FetchError::Request(_)), "{slow:?}");
}

#[tokio::test]
async fn a_busy_shop_says_when_to_come_back() {
    let (port, _) = keyed_shop().await;
    let shop = SafeClient::new(["localhost".to_owned()])
        .unwrap()
        .keyed(&format!("http://localhost:{port}/shop/"), key())
        .unwrap();
    let now = "2026-10-21T07:00:00Z".parse().unwrap();
    let at = |s: &str| Some(s.parse().unwrap());
    let busy = shop.get("api/busy", LIMITS).await.unwrap();
    assert_eq!(busy.status, 429);
    assert_eq!(busy.retry_at(now), at("2026-10-21T07:00:07Z"));
    let until = shop.get("api/busy-until", LIMITS).await.unwrap();
    assert_eq!(until.retry_at(now), at("2026-10-21T07:28:00Z"));
    let fine = shop.get("api/echo", LIMITS).await.unwrap();
    assert_eq!(fine.retry_at(now), None);
}
