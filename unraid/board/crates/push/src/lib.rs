//! Web Push: a message for a browser, by way of the push service that the browser chose.
//!
//! The service is a stranger. It gets the message encrypted for the browser (RFC 8291) and learns
//! when there was one and how long it is. It recognises the sender by a key (VAPID, RFC 8292), and
//! every subscription is bound to that key.

mod encrypt;
mod endpoint;
mod vapid;

#[cfg(test)]
mod tests;

use std::fmt;
use std::time::Duration;

use httpc::{Request, Response, Target, Trust};

pub use encrypt::MAX_PAYLOAD;
use endpoint::Endpoint;
pub use vapid::Vapid;

/// For the whole exchange with the push service.
const TIMEOUT: Duration = Duration::from_secs(15);

/// Why something cannot be used, in words for a log. It never repeats a key or the path of an
/// endpoint, because those are secrets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error(String);

impl Error {
    fn new(why: impl Into<String>) -> Error {
        Error(why.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

/// What a browser hands out when somebody subscribes, as `PushSubscription.toJSON()` names it.
/// There is no `Debug`, because together the three are a secret.
#[derive(Clone)]
pub struct Subscription {
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
}

impl Subscription {
    /// Whether messages can be sent to it at all. [`send`] checks the same, but then it is too late
    /// to tell the browser that sent it.
    pub fn check(&self) -> Result<(), Error> {
        Endpoint::parse(&self.endpoint)?;
        encrypt::message(self, b"").map(drop)
    }
}

/// What came of a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The push service has it and delivers it when the device can be reached.
    Sent,
    /// 404 or 410: this subscription has ended and will not come back.
    Gone,
    /// Everything else, with the reason in one line.
    Retry(String),
}

/// Sends one message, which takes 15 seconds at most.
///
/// - `contact`: a `mailto:` or `https:` address at which the operator of a push service can reach
///   the sender. The push services read it.
/// - `payload`: what the service worker gets, up to [`MAX_PAYLOAD`] bytes.
/// - `ttl`: how many seconds the push service keeps it for a device that is not connected.
/// - `urgent`: wakes a device that saves power.
/// - `topic`: replaces a message with the same topic that is still waiting. Up to 32 letters,
///   digits, `-` and `_`, and the push service can read it.
pub fn send(
    vapid: &Vapid,
    contact: &str,
    sub: &Subscription,
    payload: &[u8],
    ttl: u32,
    urgent: bool,
    topic: Option<&str>,
) -> Outcome {
    let message = Message {
        contact,
        payload,
        ttl,
        urgent,
        topic,
    };
    let route = |endpoint: &Endpoint| Target::Tls {
        host: endpoint.host.clone(),
        port: 443,
        trust: Trust::System,
    };
    deliver(vapid, sub, &message, route).unwrap_or_else(|e| Outcome::Retry(e.0))
}

struct Message<'a> {
    contact: &'a str,
    payload: &'a [u8],
    ttl: u32,
    urgent: bool,
    topic: Option<&'a str>,
}

/// Everything but the way to the push service, which a test replaces. What an endpoint may look like
/// is checked here, so no test can go around that.
fn deliver(
    vapid: &Vapid,
    sub: &Subscription,
    message: &Message,
    route: impl FnOnce(&Endpoint) -> Target,
) -> Result<Outcome, Error> {
    let endpoint = Endpoint::parse(&sub.endpoint)?;
    let authorization = vapid.authorization(&endpoint.origin(), message.contact)?;
    let body = encrypt::message(sub, message.payload)?;
    let ttl = message.ttl.to_string();
    let mut headers = vec![
        ("Authorization", authorization.as_str()),
        ("Content-Type", "application/octet-stream"),
        ("Content-Encoding", "aes128gcm"),
        ("TTL", ttl.as_str()),
        ("Urgency", if message.urgent { "high" } else { "normal" }),
    ];
    if let Some(topic) = message.topic {
        headers.push(("Topic", checked_topic(topic)?));
    }
    let request = Request {
        method: "POST",
        path: &endpoint.path,
        headers: &headers,
        body: &body,
        timeout: TIMEOUT,
        max_body: 64 * 1024,
    };
    httpc::send(&route(&endpoint), &request)
        .map(|response| outcome(&response))
        .map_err(|e| Error::new(e.to_string()))
}

/// RFC 8030, 5.4.
fn checked_topic(topic: &str) -> Result<&str, Error> {
    let allowed = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    if topic.is_empty() || topic.len() > 32 || !topic.bytes().all(allowed) {
        return Err(Error::new(format!(
            "{topic:?} is not a topic: 1 to 32 letters, digits, - and _"
        )));
    }
    Ok(topic)
}

fn outcome(response: &Response) -> Outcome {
    match response.status {
        200..=202 => Outcome::Sent,
        404 | 410 => Outcome::Gone,
        status => {
            let mut why = format!("HTTP {status}");
            let said = first_line(&response.body);
            if !said.is_empty() {
                why += ": ";
                why += &said;
            }
            Outcome::Retry(why)
        }
    }
}

/// The body comes from a stranger and goes into a log and onto a phone.
fn first_line(body: &[u8]) -> String {
    let line_break = |b: &u8| matches!(b, b'\r' | b'\n');
    let mut lines = body.trim_ascii_start().split(line_break);
    let printable = |b: &u8| match b {
        b' '..=b'~' => char::from(*b),
        _ => '?',
    };
    let line = lines.next().unwrap_or_default().iter().take(200);
    line.map(printable).collect::<String>().trim_end().into()
}
