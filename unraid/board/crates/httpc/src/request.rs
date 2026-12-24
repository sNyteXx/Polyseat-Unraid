//! The request as it goes over the wire.

use std::io::{self, Write};

use crate::{Request, Target, net, refused};

/// These decide where one message ends and the next begins, so only one side may write them.
const OURS: [&str; 3] = ["connection", "content-length", "transfer-encoding"];

/// Every part a caller supplies is checked before it is written: a line break in a token or in a
/// name from a settings file would otherwise become a header, or a second request.
pub fn render(target: &Target, req: &Request) -> io::Result<Vec<u8>> {
    if !is_token(req.method) {
        return Err(refused(format!("{:?} is not an HTTP method", req.method)));
    }
    // Without the path in the message: it can carry a secret, and messages end up in a log.
    if !req.path.starts_with('/') || !req.path.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(refused(
            "the request path must begin with / and must be percent-encoded",
        ));
    }
    if let Target::Tcp { host, .. } | Target::Tls { host, .. } = target {
        net::server_name(host)?;
    }

    let mut out = Vec::with_capacity(512 + req.body.len());
    write!(out, "{} {} HTTP/1.1\r\n", req.method, req.path)?;
    if !given(req, "host") {
        write!(out, "Host: {}\r\n", host(target))?;
    }
    // Saying nothing would allow every coding, and nothing here could undo one.
    if !given(req, "accept-encoding") {
        write!(out, "Accept-Encoding: identity\r\n")?;
    }
    write!(out, "Connection: close\r\n")?;
    // An empty body is worth a word only where a server would wait for one.
    if !req.body.is_empty() || matches!(req.method, "POST" | "PUT" | "PATCH") {
        write!(out, "Content-Length: {}\r\n", req.body.len())?;
    }
    for (name, value) in req.headers {
        if !is_token(name) {
            return Err(refused(format!("{name:?} is not a header name")));
        }
        if OURS.iter().any(|ours| ours.eq_ignore_ascii_case(name)) {
            return Err(refused(format!("the header {name} is not the caller's")));
        }
        // Again without the value itself.
        if !value.bytes().all(|b| matches!(b, b'\t' | b' '..=b'~')) {
            return Err(refused(format!(
                "the header {name} has a line break or another forbidden character in its value"
            )));
        }
        write!(out, "{name}: {value}\r\n")?;
    }
    out.extend_from_slice(b"\r\n");
    out.extend_from_slice(req.body);
    Ok(out)
}

/// `host:port`, or the path of the socket: what a message calls the server. Escaped, because a
/// message is one line, and a name that was refused can be anything.
pub fn authority(target: &Target) -> String {
    let name = match target {
        Target::Tcp { host, port } | Target::Tls { host, port, .. } => {
            format!("{}:{port}", bracketed(host))
        }
        Target::Unix(path) => path.display().to_string(),
    };
    name.escape_debug().to_string()
}

/// The value of `Host`, which leaves the usual port out.
fn host(target: &Target) -> String {
    match target {
        Target::Tcp { host, port: 80 }
        | Target::Tls {
            host, port: 443, ..
        } => bracketed(host),
        Target::Unix(_) => "localhost".into(),
        _ => authority(target),
    }
}

fn bracketed(host: &str) -> String {
    if host.contains(':') {
        format!("[{host}]")
    } else {
        host.into()
    }
}

fn given(req: &Request, header: &str) -> bool {
    let mut headers = req.headers.iter();
    headers.any(|(name, _)| name.eq_ignore_ascii_case(header))
}

/// RFC 9110, 5.6.2.
fn is_token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}
