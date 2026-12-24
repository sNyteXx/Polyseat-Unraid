#![allow(clippy::unwrap_used)]

mod browser;

use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD as BASE64;
use httpc::Response;
use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};

use crate::encrypt::{MAX_PAYLOAD, derive, message, seal};
use crate::endpoint::Endpoint;
use crate::vapid::claims;
use crate::{Outcome, Subscription, Vapid, checked_topic, outcome, send};

/// The browser of the example in RFC 8291.
fn subscription() -> Subscription {
    Subscription {
        endpoint: "https://fcm.googleapis.com/fcm/send/invented".into(),
        p256dh: "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4".into(),
        auth: "BTBZMqHH6r4Tts7J_aSIgg".into(),
    }
}

fn b64(text: &str) -> Vec<u8> {
    BASE64.decode(text).unwrap()
}

/// RFC 8291, section 5 and appendix A. ring cannot import the private key, so this begins at the
/// secret that both sides have agreed on.
#[test]
fn the_example_of_rfc_8291() {
    let sub = subscription();
    let ours = b64(
        "BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8",
    );
    let shared = b64("kyrL1jIIOHEzg3sM2ZWRHDRB62YACZhhSlknJ672kSs");
    let salt = b64("DGv6ra1nlYgDCS1FRnbzlw");
    let keys = derive(&shared, &b64(&sub.p256dh), &ours, &b64(&sub.auth), &salt).unwrap();
    assert_eq!(BASE64.encode(keys.key), "oIhVW04MRdy2XN9CiKLxTg");
    assert_eq!(BASE64.encode(keys.nonce), "4h_95klXJ5E_qnoN");

    let body = seal(
        &keys,
        &ours,
        &salt,
        b"When I grow up, I want to be a watermelon",
    )
    .unwrap();
    assert_eq!(
        BASE64.encode(body),
        "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27ml\
         mlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPT\
         pK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN"
    );
}

/// RFC 8292, 2.4. The signature in there is good only if every byte in front of it is the same.
#[test]
fn the_example_of_rfc_8292() {
    let signed = claims(
        "https://push.example.net",
        1_453_523_768,
        "mailto:push@example.com",
    )
    .unwrap();
    assert_eq!(
        signed,
        "eyJ0eXAiOiJKV1QiLCJhbGciOiJFUzI1NiJ9.eyJhdWQiOiJodHRwczovL3B1c2guZXhhbXBsZS5uZXQiLCJleHA\
         iOjE0NTM1MjM3NjgsInN1YiI6Im1haWx0bzpwdXNoQGV4YW1wbGUuY29tIn0"
    );
    let key = b64(
        "BA1Hxzyi1RUM1b5wjxsn7nGxAszw2u61m164i3MrAIxHF6YK5h4SDYic-dRuU_RCPCfA5aq9ojSwk5Y2EmClBPs",
    );
    let signature = b64(
        "i3CYb7t4xfxCDquptFOepC9GAu_HLGkMlMuCGSK2rpiUfnK9ojFwDXb1JrErtmysazNjjvW2L9OkSSHzvoD1oA",
    );
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, key)
        .verify(signed.as_bytes(), &signature)
        .unwrap();
}

#[test]
fn a_contact_cannot_say_more_than_one() {
    let good = [
        "mailto:board@example.com",
        "https://example.com/about?a=1&b=2",
    ];
    for contact in good {
        claims("https://push.example.net", 1, contact).unwrap();
    }
    for contact in [
        "",
        "board@example.com",
        "mailto:",
        "mailto:nobody",
        "https://",
        "http://example.com",
        "mailto:a@example.com\",\"exp\":9999999999,\"x\":\"",
        "mailto:a@example.com\\",
        "mailto:a b@example.com",
        "mailto:a@example.com\r\nX: y",
        "mailto:\u{e4}@example.com",
    ] {
        let e = claims("https://push.example.net", 1, contact).unwrap_err();
        assert!(e.to_string().contains("contact"), "{contact:?}: {e}");
    }
}

#[test]
fn a_stored_key_is_the_same_key() {
    let (new, stored) = Vapid::generate().unwrap();
    assert!(stored.bytes().all(|b| b.is_ascii_graphic()), "one line");
    let loaded = Vapid::load(&stored).unwrap();
    assert_eq!(loaded.public(), new.public());
    // As it comes back from a file somebody has opened in an editor.
    let loaded = Vapid::load(&format!("{stored}\n")).unwrap();
    assert_eq!(loaded.public(), new.public());

    let public = b64(&new.public());
    assert_eq!((public.len(), public[0]), (65, 4), "uncompressed");
    let (other, _) = Vapid::generate().unwrap();
    assert_ne!(other.public(), new.public());
}

#[test]
fn a_damaged_key_is_not_loaded() {
    let (_, stored) = Vapid::generate().unwrap();
    let mut other_half = b64(&stored);
    let private = other_half.len() - 65 - 10;
    other_half[private] ^= 1;
    for wrong in [
        "",
        "not a key",
        "AAAA",
        &stored[..stored.len() / 2],
        &format!("{stored}AAAA"),
        &BASE64.encode(other_half),
    ] {
        let e = Vapid::load(wrong).unwrap_err().to_string();
        assert!(e.contains("Web Push key is not usable"), "{e}");
        assert!(wrong.is_empty() || !e.contains(wrong), "{e}");
    }
}

#[test]
fn messages_go_to_push_services_only() {
    let long = format!("https://web.push.apple.com/{}", "x".repeat(2000));
    for (url, host, path) in [
        (
            "https://fcm.googleapis.com/fcm/send/abc:APA91b-_x",
            "fcm.googleapis.com",
            "/fcm/send/abc:APA91b-_x",
        ),
        (
            "https://fcm.googleapis.com:443/wp/x",
            "fcm.googleapis.com",
            "/wp/x",
        ),
        (
            "https://updates.push.services.mozilla.com/wpush/v2/gAAAA_-=",
            "updates.push.services.mozilla.com",
            "/wpush/v2/gAAAA_-=",
        ),
        (
            "https://wns2-par02p.notify.windows.com/w/?token=BQYA%2f%3d",
            "wns2-par02p.notify.windows.com",
            "/w/?token=BQYA%2f%3d",
        ),
        ("https://a.b.push.apple.com/", "a.b.push.apple.com", "/"),
        (&long, "web.push.apple.com", &long[26..]),
    ] {
        let endpoint = Endpoint::parse(url).unwrap();
        assert_eq!((&*endpoint.host, &*endpoint.path), (host, path), "{url}");
        assert_eq!(endpoint.origin(), format!("https://{host}"));
    }

    let too_long = format!("https://web.push.apple.com/{}", "x".repeat(2048));
    for url in [
        "",
        "fcm.googleapis.com/x",
        "http://fcm.googleapis.com/x",
        "HTTPS://fcm.googleapis.com/x",
        " https://fcm.googleapis.com/x",
        "https:///x",
        "https://fcm.googleapis.com",
        "https://fcm.googleapis.com?x",
        "https://fcm.googleapis.com#/x",
        // Hosts that look like one of them.
        "https://192.168.1.1/x",
        "https://localhost/x",
        "https://[::1]/x",
        "https://googleapis.com/x",
        "https://evil.fcm.googleapis.com/x",
        "https://fcm.googleapis.com.evil.example/x",
        "https://evilfcm.googleapis.com/x",
        "https://fcm.googleapis.com./x",
        "https://FCM.googleapis.com/x",
        "https://notify.windows.com/x",
        "https://.notify.windows.com/x",
        "https://evilnotify.windows.com/x",
        "https://x.notify.windows.com.evil.example/x",
        "https://a..push.apple.com/x",
        "https://-a.push.apple.com/x",
        "https://a-.push.apple.com/x",
        "https://a_b.push.apple.com/x",
        "https://evil.example\\.push.apple.com/x",
        "https://evil.example?.push.apple.com/x",
        "https://evil.example#.push.apple.com/x",
        "https://evil.example%2f.push.apple.com/x",
        "https://\u{430}.push.apple.com/x",
        // Users and ports.
        "https://user@fcm.googleapis.com/x",
        "https://user:password@fcm.googleapis.com/x",
        "https://evil.example@web.push.apple.com/x",
        "https://fcm.googleapis.com@evil.example/x",
        "https://fcm.googleapis.com:80/x",
        "https://fcm.googleapis.com:8443/x",
        "https://fcm.googleapis.com:/x",
        "https://fcm.googleapis.com:0443/x",
        "https://fcm.googleapis.com:443:443/x",
        // Paths.
        "https://fcm.googleapis.com/x y",
        "https://fcm.googleapis.com/x\r\nX: y",
        "https://fcm.googleapis.com/x\0",
        "https://fcm.googleapis.com/x#fragment",
        "https://fcm.googleapis.com/x\\y",
        "https://fcm.googleapis.com/\"x\"",
        "https://fcm.googleapis.com/\u{e4}",
        &too_long,
    ] {
        let e = Endpoint::parse(url).expect_err(url).to_string();
        assert!(e.len() < 300, "{e}");
    }
}

/// Nothing listens there, and nothing is even asked: the answer comes from the check.
#[test]
fn an_endpoint_that_is_none_gets_no_request() {
    let (vapid, _) = Vapid::generate().unwrap();
    let sub = Subscription {
        endpoint: "https://127.0.0.1/secret".into(),
        ..subscription()
    };
    let e = sub.check().unwrap_err().to_string();
    let contact = "mailto:board@example.com";
    let sent = send(&vapid, contact, &sub, b"{}", 60, false, None);
    assert_eq!(sent, Outcome::Retry(e.clone()));
    assert!(e.contains("not the push service"), "{e}");
    assert!(!e.contains("secret"), "{e}");
}

#[test]
fn a_message_is_one_record_or_none() {
    let sub = subscription();
    assert_eq!(MAX_PAYLOAD, 3993, "RFC 8291, section 4");
    assert_eq!(message(&sub, &[0; MAX_PAYLOAD]).unwrap().len(), 4096);
    let e = message(&sub, &[0; MAX_PAYLOAD + 1]).unwrap_err();
    assert!(e.to_string().contains("3993 bytes"), "{e}");
    // The salt and our key are new for each message, even when the text is the same.
    let (one, two) = (message(&sub, b"x").unwrap(), message(&sub, b"x").unwrap());
    assert_ne!(one[..16], two[..16]);
    assert_ne!(one[21..86], two[21..86]);
}

#[test]
fn a_subscription_is_checked_as_a_whole() {
    subscription().check().unwrap();
    let mut padded = subscription();
    padded.p256dh.push('=');
    padded.auth.push_str("==");
    padded.check().unwrap();

    let wrong = |change: fn(&mut Subscription), expected: &str| {
        let mut sub = subscription();
        change(&mut sub);
        let e = sub.check().unwrap_err().to_string();
        assert!(e.contains(expected), "{e}");
        assert!(!e.contains("BCVx") && !e.contains("BTBZ"), "{e}");
    };
    wrong(
        |s| s.endpoint = "https://example.com/".into(),
        "example.com",
    );
    wrong(|s| s.p256dh.clear(), "p256dh");
    wrong(|s| s.p256dh.truncate(43), "p256dh");
    wrong(|s| s.p256dh = s.p256dh.replace('_', "/"), "p256dh");
    // The right size, but no point of the curve.
    wrong(|s| s.p256dh.replace_range(40..41, "A"), "p256dh");
    wrong(|s| s.p256dh.replace_range(0..1, "A"), "p256dh");
    wrong(|s| s.auth.clear(), "auth");
    wrong(|s| s.auth.push_str("AA"), "auth");
    wrong(|s| s.auth.insert(3, '\n'), "auth");
}

#[test]
fn a_topic_is_a_short_word() {
    let long = "x".repeat(32);
    for topic in ["seat1", "a-b_C9", &long] {
        assert_eq!(checked_topic(topic).unwrap(), topic);
    }
    for topic in ["", "a b", "a\r\nX: y", "a.b", "\u{e4}", &"x".repeat(33)] {
        checked_topic(topic).unwrap_err();
    }
}

#[test]
fn an_answer_becomes_one_line() {
    let answer = |status, body: &[u8]| {
        outcome(&Response {
            status,
            headers: Vec::new(),
            body: body.into(),
        })
    };
    let retry = |why: &str| Outcome::Retry(why.into());
    for status in [200, 201, 202] {
        assert_eq!(answer(status, b"anything"), Outcome::Sent);
    }
    for status in [404, 410] {
        assert_eq!(answer(status, b"anything"), Outcome::Gone);
    }
    for status in [203, 204, 301, 400, 401, 403, 413, 429, 500, 503] {
        assert_eq!(answer(status, b""), retry(&format!("HTTP {status}")));
    }
    assert_eq!(
        answer(403, b"\r\n {\"reason\":\"BadJwtToken\"} \r\nmore"),
        retry("HTTP 403: {\"reason\":\"BadJwtToken\"}")
    );
    assert_eq!(
        answer(500, b"\x1b[31mred\x07 \xc3\xa4\xff\ttab"),
        retry("HTTP 500: ?[31mred? ????tab")
    );
    let Outcome::Retry(long) = answer(500, &[b'x'; 5000]) else {
        panic!()
    };
    assert_eq!(long.len(), "HTTP 500: ".len() + 200);
}

/// One key serves all threads that send.
#[test]
fn a_key_can_be_shared() {
    fn shared<T: Send + Sync>() {}
    shared::<Vapid>();
}
