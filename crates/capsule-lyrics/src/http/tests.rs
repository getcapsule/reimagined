use super::*;

#[test]
fn retry_after_accepts_seconds_and_http_dates() {
    assert_eq!(retry_after(Some("120")), 120);
    assert!(retry_after(Some("Mon, 30 Nov 2099 12:00:00 GMT")) > 60);
    assert_eq!(retry_after(None), 60);
}

async fn server(response: String) -> (String, tokio::task::JoinHandle<String>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        loop {
            let mut bytes = [0; 1024];
            let count = socket.read(&mut bytes).await.unwrap();
            request.extend_from_slice(&bytes[..count]);
            if count == 0 || request.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
        }
        socket.write_all(response.as_bytes()).await.unwrap();
        String::from_utf8(request).unwrap()
    });
    (url, task)
}

fn client() -> Http {
    Http {
        client: reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_millis(500))
            .redirect(redirect_policy())
            .build()
            .unwrap(),
        cooldowns: Mutex::default(),
    }
}

#[tokio::test]
#[ignore = "requires loopback TCP permission; CI runs with --include-ignored"]
async fn transport_handles_not_found_rate_limits_and_oversized_chunked_responses() {
    let http = client();
    let (url, task) =
        server("HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into())
            .await;
    assert!(
        http.get(Request::new(&url).unwrap())
            .await
            .unwrap()
            .is_none()
    );
    task.await.unwrap();
    let (url,task)=server("HTTP/1.1 429 Too Many Requests\r\nRetry-After: 120\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()).await;
    assert!(matches!(
        http.get(Request::new(&url).unwrap()).await,
        Err(Error::RateLimited(120))
    ));
    task.await.unwrap();
    assert!(matches!(
        http.get(Request::new(&url).unwrap()).await,
        Err(Error::RateLimited(_))
    ));
    let body = "x".repeat(MAX_RESPONSE_BYTES + 1);
    let response = format!(
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n",
        body.len()
    );
    let (url, task) = server(response).await;
    assert!(matches!(
        http.get(Request::new(&url).unwrap()).await,
        Err(Error::TooLarge)
    ));
    task.await.unwrap();
}

#[tokio::test]
#[ignore = "requires loopback TCP permission; CI runs with --include-ignored"]
async fn cross_origin_redirects_never_forward_authorization() {
    let (target, target_task) =
        server("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".into()).await;
    let (url,source_task)=server(format!("HTTP/1.1 302 Found\r\nLocation: {target}/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")).await;
    let mut request = Request::new(&url).unwrap();
    request.headers.insert(
        "authorization",
        reqwest::header::HeaderValue::from_static("Bearer fixture"),
    );
    assert!(matches!(client().get(request).await, Err(Error::Http(302))));
    let sent = source_task.await.unwrap();
    assert!(
        sent.to_lowercase()
            .contains("authorization: bearer fixture")
    );
    assert!(!target_task.is_finished());
    target_task.abort();
}
