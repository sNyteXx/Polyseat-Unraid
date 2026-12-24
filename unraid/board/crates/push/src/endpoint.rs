//! The address a browser gives for its messages.
//!
//! It comes from the client, and the board would send a request to whatever it says. So it can only
//! choose among the push services of the browsers, and nothing in it is taken as it is.

use crate::Error;

/// Chrome and most of its relatives, Firefox.
const SERVICES: [&str; 2] = ["fcm.googleapis.com", "updates.push.services.mozilla.com"];

/// Edge and Safari, which give their servers names of their own below these.
const DOMAINS: [&str; 2] = [".notify.windows.com", ".push.apple.com"];

/// The longest ones, from Windows, have some 700 characters.
const MAX_LENGTH: usize = 2048;

#[derive(Debug)]
pub struct Endpoint {
    pub host: String,
    /// With the query.
    pub path: String,
}

impl Endpoint {
    pub fn parse(url: &str) -> Result<Endpoint, Error> {
        if url.len() > MAX_LENGTH {
            return Err(Error::new("the endpoint of the subscription is too long"));
        }
        let Some((authority, path)) = url
            .strip_prefix("https://")
            .and_then(|rest| rest.find('/').map(|slash| rest.split_at(slash)))
        else {
            return Err(Error::new(
                "the endpoint of the subscription is not an https address",
            ));
        };
        // Everything else that can stand here (a user, a password, another port, an address) makes
        // the host one that is not in the list.
        let host = authority.strip_suffix(":443").unwrap_or(authority);
        if !is_push_service(host) {
            let shown: String = host.chars().take(80).collect();
            return Err(Error::new(format!(
                "{shown:?} is not the push service of a browser"
            )));
        }
        if !path.bytes().all(is_path) {
            return Err(Error::new(
                "the endpoint of the subscription has characters that do not belong there",
            ));
        }
        Ok(Endpoint {
            host: host.into(),
            path: path.into(),
        })
    }

    /// As VAPID wants it: without the port, because it is the usual one.
    pub fn origin(&self) -> String {
        format!("https://{}", self.host)
    }
}

fn is_push_service(host: &str) -> bool {
    let own_name = |domain| host.strip_suffix(domain).is_some_and(is_name);
    SERVICES.contains(&host) || DOMAINS.into_iter().any(own_name)
}

/// One or more labels. In lower case only, which is how a browser writes a host.
fn is_name(name: &str) -> bool {
    name.split('.').all(|label| {
        let allowed = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
        (1..=63).contains(&label.len())
            && label.bytes().all(allowed)
            && !label.starts_with('-')
            && !label.ends_with('-')
    })
}

/// What RFC 3986 allows in a path and a query. No fragment: that never leaves a browser.
fn is_path(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@/?%".contains(&b)
}
