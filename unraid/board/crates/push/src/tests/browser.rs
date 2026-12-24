//! From end to end, with a node script as the browser and its push service.

use std::io::{BufRead, BufReader, Lines};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD as BASE64;
use httpc::Target;
use serde_json::{Value, json};

use crate::{MAX_PAYLOAD, Message, Outcome, Subscription, Vapid, deliver};

struct Browser {
    process: Child,
    lines: Lines<BufReader<ChildStdout>>,
    port: u16,
    p256dh: String,
    auth: String,
}

impl Browser {
    fn start() -> Browser {
        let node = std::env::var("NODE").unwrap_or_else(|_| "node".into());
        let mut process = Command::new(node)
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/src/tests/browser.mjs"
            ))
            .stdout(Stdio::piped())
            .spawn()
            .expect("this test needs node, in PATH or named by NODE");
        let mut lines = BufReader::new(process.stdout.take().unwrap()).lines();
        let hello: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        let text = |name: &str| hello[name].as_str().unwrap().to_owned();
        Browser {
            process,
            lines,
            port: hello["port"].as_u64().unwrap().try_into().unwrap(),
            p256dh: text("p256dh"),
            auth: text("auth"),
        }
    }

    /// The real address of a push service. Only the connection goes somewhere else.
    fn subscription(&self, status: u16) -> Subscription {
        Subscription {
            endpoint: format!("https://fcm.googleapis.com/fcm/send/{status}"),
            p256dh: self.p256dh.clone(),
            auth: self.auth.clone(),
        }
    }

    fn receive(&mut self, vapid: &Vapid, message: &Message, status: u16) -> (Outcome, Value) {
        let port = self.port;
        let route = |endpoint: &crate::endpoint::Endpoint| {
            assert_eq!(endpoint.host, "fcm.googleapis.com");
            let host = "127.0.0.1".into();
            Target::Tcp { host, port }
        };
        let outcome = deliver(vapid, &self.subscription(status), message, route).unwrap();
        let report = self.lines.next().unwrap().unwrap();
        (outcome, serde_json::from_str(&report).unwrap())
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

#[test]
fn a_browser_can_read_what_was_sent() {
    let mut browser = Browser::start();
    let (vapid, _) = Vapid::generate().unwrap();
    let full: Vec<u8> = (0..MAX_PAYLOAD).map(|i| (i % 256) as u8).collect();
    for payload in [
        &br#"{"title":"Seat 1","body":"startet"}"#[..],
        "\u{dc}berraschung \u{1f3ae}".as_bytes(),
        b"",
        // What looks like padding must arrive too.
        b"ends like a record\x02\0\0",
        &full,
    ] {
        let message = Message {
            contact: "mailto:board@example.com",
            payload,
            ttl: 3600,
            urgent: true,
            topic: Some("seat1"),
        };
        let (outcome, report) = browser.receive(&vapid, &message, 201);
        assert_eq!(report["error"], Value::Null);
        assert_eq!(outcome, Outcome::Sent);
        assert_eq!(report["payload"], BASE64.encode(payload));
        assert_eq!(report["size"], payload.len() + 103);

        assert_eq!(report["method"], "POST");
        assert_eq!(report["url"], "/fcm/send/201");
        let headers = &report["headers"];
        assert_eq!(headers["content-encoding"], "aes128gcm");
        assert_eq!(headers["ttl"], "3600");
        assert_eq!(headers["urgency"], "high");
        assert_eq!(headers["topic"], "seat1");

        let signer = &report["vapid"];
        assert_eq!(signer["key"], vapid.public());
        assert_eq!(signer["header"], json!({"typ": "JWT", "alg": "ES256"}));
        assert_eq!(signer["claims"]["aud"], "https://fcm.googleapis.com");
        assert_eq!(signer["claims"]["sub"], "mailto:board@example.com");
        assert_eq!(signer["claims"].as_object().unwrap().len(), 3);
        let expires = signer["claims"]["exp"].as_u64().unwrap();
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let left = expires - now.as_secs();
        assert!((11 * 3600..=12 * 3600).contains(&left), "{left} s");
    }
}

#[test]
fn a_push_service_is_understood() {
    let mut browser = Browser::start();
    let (vapid, _) = Vapid::generate().unwrap();
    let message = Message {
        contact: "https://example.com/board",
        payload: b"{}",
        ttl: 0,
        urgent: false,
        topic: None,
    };
    let retry = |why: &str| Outcome::Retry(why.into());
    for (status, expected) in [
        (201, Outcome::Sent),
        (404, Outcome::Gone),
        (410, Outcome::Gone),
        (403, retry("HTTP 403: first line")),
        (302, retry("HTTP 302: first line")),
        (503, retry("HTTP 503: first line")),
    ] {
        let (outcome, report) = browser.receive(&vapid, &message, status);
        assert_eq!(outcome, expected, "{report}");
        assert_eq!(report["headers"]["ttl"], "0");
        assert_eq!(report["headers"]["urgency"], "normal");
        assert_eq!(report["headers"]["topic"], Value::Null);
    }
}
