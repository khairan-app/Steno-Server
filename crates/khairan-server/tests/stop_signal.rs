//! The signals that stop the server. Alone in its file: a signal reaches the whole test process.
#![cfg(test)]

use std::process::Command;
use std::time::Duration;

use khairan_server::http::stop_signal;

#[tokio::test]
async fn sigterm_and_sigint_ask_the_server_to_stop() {
    for signal in ["TERM", "INT"] {
        // Registered before the signal is sent: unregistered, it would end the test process.
        let stopped = stop_signal().unwrap();
        let kill = Command::new("kill").args(["-s", signal, &std::process::id().to_string()]).status().unwrap();
        assert!(kill.success());
        tokio::time::timeout(Duration::from_secs(5), stopped).await.unwrap();
    }
}
