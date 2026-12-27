//! The probe of the `health` command: it reaches this computer and nothing else.
#![cfg(test)]

use std::net::SocketAddr;
use std::time::Duration;

use khairan_server_outbound::ask_own_health;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

const WITHIN: Duration = Duration::from_millis(500);

/// Something on a loopback port that reads a request and says `answer`.
async fn saying(answer: &'static [u8]) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let _ = stream.read(&mut [0; 1024]).await;
        let _ = stream.write_all(answer).await;
        // Kept open, so that what says nothing is silent rather than gone.
        tokio::time::sleep(Duration::from_secs(5)).await;
    });
    address
}

#[tokio::test]
async fn only_an_ok_answer_is_healthy() {
    let ok = saying(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok").await;
    assert_eq!(ask_own_health(ok, false, WITHIN).await, Ok(()));
    let failing = saying(b"HTTP/1.1 500 Internal Server Error\r\n\r\n").await;
    assert!(ask_own_health(failing, false, WITHIN).await.is_err());
    let silent = saying(b"").await;
    assert!(ask_own_health(silent, false, WITHIN).await.is_err());
}

/// A server that ends TLS answers what is not TLS with an alert: it is reading.
#[tokio::test]
async fn with_tls_an_alert_is_an_answer() {
    let alert = saying(&[0x15, 0x03, 0x03, 0x00, 0x02, 0x02, 0x32]).await;
    assert_eq!(ask_own_health(alert, true, WITHIN).await, Ok(()));
    let silent = saying(b"").await;
    assert!(ask_own_health(silent, true, WITHIN).await.is_err());
}

#[tokio::test]
async fn nothing_but_this_computer_is_asked() {
    for elsewhere in ["192.0.2.1:8080", "[2001:db8::1]:8080", "0.0.0.0:8080"] {
        let answer = ask_own_health(elsewhere.parse().unwrap(), false, WITHIN).await;
        assert_eq!(answer, Err("only this computer is asked"), "{elsewhere}");
    }
}
