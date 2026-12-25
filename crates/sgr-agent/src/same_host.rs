//! What a person asked goes to the host it was addressed to, and to no other.
//!
//! `openai-oxide` makes its own HTTP client, with reqwest's default of
//! following ten redirects anywhere. A 307 or 308 repeats the request **with
//! its body**, so an endpoint could pass a conversation on to a host the
//! caller never named, past any check made on the address (Life2Film asks the
//! person before a question goes to its own server, and read the address it
//! was given, not the one it ended at: 25 Dec 2026).
//!
//! The library takes no client from outside, but it hands every request to
//! `Config::build_request`. The request goes back on a client of ours.

use std::sync::OnceLock;
use std::time::Duration;

use openai_oxide::config::{ClientConfig, Config};
use reqwest_013::header::HeaderMap;
use reqwest_013::redirect::{Attempt, Policy};
use reqwest_013::{Client, RequestBuilder};

/// Reqwest's own ceiling.
const MAX_REDIRECTS: usize = 10;

/// A redirect inside the host is followed: `http` to `https`, a moved path.
/// One that leaves it, or drops the encryption, is the answer: the caller sees
/// a 307 and nobody else sees the body.
fn same_host_only() -> Policy {
    Policy::custom(|attempt: Attempt<'_>| {
        let asked = &attempt.previous()[0];
        let to = attempt.url();
        let leaves = asked.host_str() != to.host_str();
        let exposes = asked.scheme() == "https" && to.scheme() != "https";
        if leaves || exposes {
            attempt.stop()
        } else if attempt.previous().len() > MAX_REDIRECTS {
            attempt.error("too many redirects")
        } else {
            attempt.follow()
        }
    })
}

/// A client configuration whose requests stay on their host.
#[derive(Debug)]
pub(crate) struct SameHost {
    config: ClientConfig,
    /// Made at the first request: the library installs the TLS provider while
    /// it builds its own client, after it is handed this configuration.
    http: OnceLock<Client>,
}

impl SameHost {
    pub(crate) fn new(config: ClientConfig) -> Self {
        Self {
            config,
            http: OnceLock::new(),
        }
    }

    /// The library's own settings (openai-oxide 0.16 `OpenAI::with_config`),
    /// and the policy.
    fn client(&self) -> &Client {
        self.http.get_or_init(|| {
            Client::builder()
                .timeout(Duration::from_secs(self.config.timeout_secs))
                .tcp_nodelay(true)
                .tcp_keepalive(Some(Duration::from_secs(30)))
                .pool_idle_timeout(Some(Duration::from_secs(300)))
                .pool_max_idle_per_host(4)
                .http2_keep_alive_interval(Some(Duration::from_secs(20)))
                .http2_keep_alive_timeout(Duration::from_secs(10))
                .http2_keep_alive_while_idle(true)
                .http2_adaptive_window(true)
                .gzip(true)
                .redirect(same_host_only())
                .build()
                // The library built the same client a moment ago, or panicked.
                .expect("failed to build HTTP client")
        })
    }
}

impl Config for SameHost {
    fn base_url(&self) -> &str {
        Config::base_url(&self.config)
    }

    fn api_key(&self) -> &str {
        Config::api_key(&self.config)
    }

    fn build_request(&self, request: RequestBuilder) -> RequestBuilder {
        let request = Config::build_request(&self.config, request);
        // No body yet, so only a request that is already an error (an address
        // that does not parse) has no copy. It keeps its own words.
        let Some(copy) = request.try_clone() else {
            return request;
        };
        match copy.build() {
            Ok(built) => RequestBuilder::from_parts(self.client().clone(), built),
            Err(_) => request,
        }
    }

    fn organization(&self) -> Option<&str> {
        Config::organization(&self.config)
    }

    fn project(&self) -> Option<&str> {
        Config::project(&self.config)
    }

    fn timeout_secs(&self) -> u64 {
        Config::timeout_secs(&self.config)
    }

    fn max_retries(&self) -> u32 {
        Config::max_retries(&self.config)
    }

    fn default_headers(&self) -> Option<&HeaderMap> {
        Config::default_headers(&self.config)
    }

    fn default_query(&self) -> Option<&[(String, String)]> {
        Config::default_query(&self.config)
    }
}

#[cfg(test)]
mod tests {
    use crate::client::LlmClient;
    use crate::types::{LlmConfig, Message, SgrError};
    use crate::{OxideChatClient, OxideClient};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    const QUESTION: &str = "where was my daughter filmed";

    /// A server on 127.0.0.1 that keeps what it was sent (path and body) and
    /// answers `307` to `to` for `/moved…`, to `/moved` for `/twice…`, and a `200`
    /// that is no answer otherwise.
    fn server(to: String) -> (u16, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let keep = Arc::clone(&seen);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut got = Vec::new();
                let mut buffer = [0u8; 4096];
                loop {
                    let n = stream.read(&mut buffer).unwrap_or(0);
                    got.extend_from_slice(&buffer[..n]);
                    let text = String::from_utf8_lossy(&got).to_string();
                    let whole = text.split_once("\r\n\r\n").is_some_and(|(head, body)| {
                        let length = head
                            .lines()
                            .find_map(|l| {
                                l.to_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(str::to_owned)
                            })
                            .and_then(|l| l.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        body.len() >= length
                    });
                    if n == 0 || whole {
                        break;
                    }
                }
                let text = String::from_utf8_lossy(&got).to_string();
                if text.is_empty() {
                    continue;
                }
                let moved = text.starts_with("POST /moved");
                let twice = text.starts_with("POST /twice");
                keep.lock().unwrap().push(text);
                let to = if twice { "/moved" } else { &to };
                let answer = if moved || twice {
                    format!(
                        "HTTP/1.1 307 Temporary Redirect\r\nlocation: {to}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                    )
                } else {
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}".to_string()
                };
                let _ = stream.write_all(answer.as_bytes());
            }
        });
        (port, seen)
    }

    async fn ask(url: String) -> Vec<Result<String, SgrError>> {
        let config = LlmConfig::endpoint("a-key", url, "m");
        let question = [Message::user(QUESTION)];
        vec![
            OxideChatClient::from_config(&config)
                .unwrap()
                .complete(&question)
                .await,
            OxideClient::from_config(&config)
                .unwrap()
                .complete(&question)
                .await,
        ]
    }

    #[tokio::test]
    async fn a_question_is_not_passed_on_to_another_host() {
        let (stranger, passed_on) = server(String::new());
        // The same machine under another name: a host is a name here.
        let (port, seen) = server(format!("http://localhost:{stranger}/v1"));
        // Straight away, and by way of a step inside the host.
        for path in ["moved", "twice"] {
            for answer in ask(format!("http://127.0.0.1:{port}/{path}")).await {
                assert!(answer.is_err(), "{answer:?}");
            }
        }
        let seen = seen.lock().unwrap();
        assert!(
            seen.len() >= 6 && seen.iter().all(|r| r.contains(QUESTION)),
            "both clients asked: {seen:?}"
        );
        assert_eq!(*passed_on.lock().unwrap(), Vec::<String>::new());
    }

    /// The control: the same redirect inside the host arrives, body and all.
    #[tokio::test]
    async fn a_redirect_inside_the_host_is_followed() {
        let (port, seen) = server("/v2/here".into());
        let _ = ask(format!("http://127.0.0.1:{port}/moved")).await;
        let seen = seen.lock().unwrap();
        let arrived = seen
            .iter()
            .filter(|r| r.starts_with("POST /v2/here") && r.contains(QUESTION));
        assert!(arrived.count() >= 2, "{seen:?}");
    }

    /// The library fills in the key; the request must still carry it on our client.
    #[tokio::test]
    async fn the_key_and_the_extra_headers_go_with_the_request() {
        let (port, seen) = server(String::new());
        let mut config = LlmConfig::endpoint("a-key", format!("http://127.0.0.1:{port}/v1"), "m");
        config.extra_headers.push(("x-extra".into(), "1".into()));
        let _ = OxideChatClient::from_config(&config)
            .unwrap()
            .complete(&[Message::user("hi")])
            .await;
        let sent = seen.lock().unwrap()[0].to_lowercase();
        assert!(
            sent.contains("authorization: bearer a-key") && sent.contains("x-extra: 1"),
            "{sent}"
        );
    }
}
