//! `LlmConfig.timeout_secs` must bound a call that never answers.
//!
//! `vg direct` sat 7 min on one request with timeout_secs = 300 and no
//! error, no retry line — so the question is whether the number reaches
//! the socket at all. A listener that accepts and never replies is the
//! known-answer input: the call must fail near the timeout, not hang.
#![cfg(feature = "agent")]

use std::net::TcpListener;
use std::time::{Duration, Instant};

use sgr_agent::client::LlmClient;
use sgr_agent::llm::Llm;
use sgr_agent::types::{LlmConfig, Message};

#[tokio::test]
async fn a_silent_server_fails_the_call_at_the_timeout() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for s in listener.incoming().flatten() {
            held.push(s); // accept, read nothing, answer nothing
        }
    });
    let mut cfg = LlmConfig::endpoint("k", format!("http://{addr}/v1"), "m");
    cfg.use_chat_api = true;
    cfg.websocket = false;
    cfg.timeout_secs = Some(2);
    cfg.max_retries = Some(0);
    let llm = Llm::new(&cfg);
    let schema = serde_json::json!({"type":"object","properties":{"a":{"type":"string"}}});
    let t = Instant::now();
    let r = tokio::time::timeout(
        Duration::from_secs(30),
        llm.structured_call(&[Message::user("hi")], &schema),
    )
    .await;
    let took = t.elapsed();
    assert!(
        r.is_ok(),
        "the call was still pending after 30 s — timeout_secs never reached the request"
    );
    assert!(r.unwrap().is_err(), "a silent server cannot have answered");
    assert!(
        took < Duration::from_secs(10),
        "failed after {took:?}, timeout was 2 s"
    );
}
