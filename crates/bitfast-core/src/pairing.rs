//! QR pairing payloads.
//!
//! Two link formats exist and must never be confused:
//!
//! * **Native (TLS):** `bitfast://pair?ip=…&port=…&code=…&fp=…`
//!   Used by the Flutter app through the Rust bridge. `fp` is the SHA-256
//!   fingerprint of the host's ephemeral certificate; the client pins it and
//!   refuses to talk to a host that presents anything else. The transport is
//!   TLS 1.3.
//! * **Browser (plain HTTP):** `http://ip:port/#p=CODE`
//!   Used only by Chrome/Safari on the same LAN. It is **unencrypted** and the
//!   parsing here records that, so no caller can mistake one mode for the other.
//!
//! Both formats keep the pairing code out of the HTTP request line: in the
//! browser link it lives in the fragment, in the native link it travels inside
//! the QR code only and is sent once over TLS.

use std::net::IpAddr;

use crate::error::{CoreError, Result};
use crate::tls::Fingerprint;
use crate::tokens::{normalize_pairing_code, PAIRING_ALPHABET, PAIRING_CODE_LEN};

/// Scheme of the native app-to-app pairing link.
pub const NATIVE_LINK_PREFIX: &str = "bitfast://pair";
/// Scheme of the browser pairing link.
pub const BROWSER_LINK_PREFIX: &str = "http://";

/// Which transport a pairing payload is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    /// TLS 1.3 with a pinned certificate. Native clients only.
    NativeTls,
    /// Plain HTTP, no encryption, no pinning. Browser clients only.
    Browser,
}

impl Transport {
    /// True when the transport encrypts the connection.
    pub fn is_encrypted(self) -> bool {
        matches!(self, Transport::NativeTls)
    }

    /// Short label for UI and logs. Never contains secrets.
    pub fn label(self) -> &'static str {
        match self {
            Transport::NativeTls => "encrypted (TLS 1.3, pinned certificate)",
            Transport::Browser => "unencrypted HTTP on the local network",
        }
    }
}

/// A validated pairing payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingPayload {
    pub transport: Transport,
    /// Address the host is reachable at on the local network.
    pub ip: String,
    pub port: u16,
    /// Normalized pairing code (uppercase, no separators).
    pub pairing_code: String,
    /// Pinned certificate fingerprint. Always `Some` for [`Transport::NativeTls`]
    /// and always `None` for [`Transport::Browser`].
    pub fingerprint: Option<Fingerprint>,
}

impl PairingPayload {
    /// The host address as `ip:port`, the form users type and read.
    pub fn address(&self) -> String {
        format!("{}:{}", self.ip, self.port)
    }

    /// Rebuild the link this payload came from (used by tests and by the host UI).
    pub fn to_link(&self) -> String {
        match self.transport {
            Transport::NativeTls => match &self.fingerprint {
                Some(fingerprint) => native_link(
                    &self.ip,
                    self.port,
                    &self.pairing_code,
                    fingerprint.as_hex(),
                ),
                None => String::new(),
            },
            Transport::Browser => browser_link(&self.ip, self.port, &self.pairing_code),
        }
    }
}

/// Build the native (TLS) pairing link that goes into the QR code.
pub fn native_link(ip: &str, port: u16, pairing_code: &str, fingerprint_hex: &str) -> String {
    format!("{NATIVE_LINK_PREFIX}?ip={ip}&port={port}&code={pairing_code}&fp={fingerprint_hex}")
}

/// Build the browser pairing link. Plain HTTP: no fingerprint is involved.
pub fn browser_link(ip: &str, port: u16, pairing_code: &str) -> String {
    format!("{BROWSER_LINK_PREFIX}{ip}:{port}/#p={pairing_code}")
}

/// Parse a pairing link, accepting either format.
///
/// The returned [`Transport`] says which one it was, so callers cannot
/// accidentally treat an unencrypted browser link as a pinned TLS session.
pub fn parse(link: &str) -> Result<PairingPayload> {
    let link = link.trim();
    if link.starts_with(NATIVE_LINK_PREFIX) {
        parse_native(link)
    } else if link.starts_with(BROWSER_LINK_PREFIX) {
        parse_browser(link)
    } else {
        Err(CoreError::BadRequest(format!(
            "not a Bit-Fast pairing link: it must start with {NATIVE_LINK_PREFIX}? or {BROWSER_LINK_PREFIX}"
        )))
    }
}

fn parse_native(link: &str) -> Result<PairingPayload> {
    let query = link
        .strip_prefix(NATIVE_LINK_PREFIX)
        .and_then(|rest| rest.strip_prefix('?'))
        .ok_or_else(|| {
            CoreError::BadRequest(format!(
                "native pairing link has no query: {NATIVE_LINK_PREFIX}?"
            ))
        })?;

    let mut ip = None;
    let mut port = None;
    let mut code = None;
    let mut fingerprint = None;
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (key, value) = pair
            .split_once('=')
            .ok_or_else(|| CoreError::BadRequest(format!("malformed pairing parameter: {pair}")))?;
        match key {
            "ip" => ip = Some(value.to_string()),
            "port" => {
                let parsed: u16 = value
                    .parse()
                    .map_err(|_| CoreError::BadRequest(format!("bad port: {value}")))?;
                port = Some(parsed);
            }
            "code" => code = Some(normalize_pairing_code(value)),
            "fp" => fingerprint = Some(Fingerprint::parse(value)?),
            // Unknown parameters are ignored so a newer host can add fields
            // without breaking an installed client.
            _ => {}
        }
    }

    let ip = ip.ok_or_else(|| CoreError::BadRequest("pairing link has no ip".to_string()))?;
    let port = port.ok_or_else(|| CoreError::BadRequest("pairing link has no port".to_string()))?;
    let pairing_code =
        code.ok_or_else(|| CoreError::BadRequest("pairing link has no code".to_string()))?;
    let fingerprint = fingerprint.ok_or_else(|| {
        CoreError::BadRequest("pairing link has no certificate fingerprint".to_string())
    })?;

    validate_address(&ip, port)?;
    validate_code(&pairing_code)?;

    Ok(PairingPayload {
        transport: Transport::NativeTls,
        ip,
        port,
        pairing_code,
        fingerprint: Some(fingerprint),
    })
}

fn parse_browser(link: &str) -> Result<PairingPayload> {
    let rest = link
        .strip_prefix(BROWSER_LINK_PREFIX)
        .ok_or_else(|| CoreError::BadRequest("not a browser pairing link".to_string()))?;
    let (authority, fragment) = rest.split_once('#').ok_or_else(|| {
        CoreError::BadRequest("browser pairing link has no #p= fragment".to_string())
    })?;
    let authority = authority.trim_end_matches('/');
    let (ip, port) = authority
        .rsplit_once(':')
        .ok_or_else(|| CoreError::BadRequest(format!("browser link has no port: {authority}")))?;
    let port: u16 = port
        .parse()
        .map_err(|_| CoreError::BadRequest(format!("bad port: {port}")))?;
    let pairing_code = fragment.strip_prefix("p=").ok_or_else(|| {
        CoreError::BadRequest("browser link fragment is not p=<code>".to_string())
    })?;
    let pairing_code = normalize_pairing_code(pairing_code);

    validate_address(ip, port)?;
    validate_code(&pairing_code)?;

    Ok(PairingPayload {
        transport: Transport::Browser,
        ip: ip.to_string(),
        port,
        pairing_code,
        fingerprint: None,
    })
}

/// Only private, loopback or CGNAT addresses are valid hosts: a pairing link is
/// never a route to anything on the public internet.
fn validate_address(ip: &str, port: u16) -> Result<()> {
    let parsed: IpAddr = ip
        .parse()
        .map_err(|_| CoreError::BadRequest(format!("bad address: {ip}")))?;
    if port == 0 {
        return Err(CoreError::BadRequest("pairing link has port 0".to_string()));
    }
    let private = match parsed {
        IpAddr::V4(v4) => {
            v4.is_private() || v4.is_loopback() || {
                // 100.64.0.0/10 (CGNAT, used by some home routers).
                let octets = v4.octets();
                octets[0] == 100 && (64..128).contains(&octets[1])
            }
        }
        IpAddr::V6(v6) => v6.is_loopback(),
    };
    if !private {
        return Err(CoreError::BadRequest(format!(
            "{ip} is not a private local-network address"
        )));
    }
    Ok(())
}

fn validate_code(code: &str) -> Result<()> {
    if code.len() != PAIRING_CODE_LEN
        || !code
            .chars()
            .all(|ch| ch.is_ascii() && PAIRING_ALPHABET.contains(&(ch as u8)))
    {
        return Err(CoreError::BadRequest(
            "pairing code is not a valid Bit-Fast code".to_string(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CODE: &str = "ABCD-EFGH-JKMN";
    const PIN: &str = "9f2c4a0b8d6e5c3f1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d5e6f7081";

    fn native() -> String {
        native_link("192.168.1.20", 47823, CODE, PIN)
    }

    #[test]
    fn native_link_round_trips() {
        let payload = parse(&native()).unwrap();
        assert_eq!(payload.transport, Transport::NativeTls);
        assert!(payload.transport.is_encrypted());
        assert_eq!(payload.ip, "192.168.1.20");
        assert_eq!(payload.port, 47823);
        assert_eq!(payload.pairing_code, "ABCDEFGHJKMN");
        let fingerprint = payload.fingerprint.as_ref().unwrap();
        assert_eq!(fingerprint.as_hex(), PIN);
        assert_eq!(payload.address(), "192.168.1.20:47823");
        // The rebuilt link carries the normalized code, not the dashed one that
        // was typed into the QR payload.
        assert_eq!(
            payload.to_link(),
            native_link("192.168.1.20", 47823, "ABCDEFGHJKMN", PIN)
        );
    }

    #[test]
    fn native_link_requires_a_fingerprint() {
        let link = format!("bitfast://pair?ip=192.168.1.20&port=47823&code={CODE}");
        let error = parse(&link).unwrap_err();
        assert!(matches!(error, CoreError::BadRequest(_)));

        let empty = format!("bitfast://pair?ip=192.168.1.20&port=47823&code={CODE}&fp=");
        assert!(matches!(
            parse(&empty).unwrap_err(),
            CoreError::BadRequest(_)
        ));
    }

    #[test]
    fn a_mismatched_pin_does_not_match() {
        let payload = parse(&native()).unwrap();
        let pinned = payload.fingerprint.unwrap();
        let other = Fingerprint::parse(&"1".repeat(64)).unwrap();
        assert!(!pinned.matches(&other));
        assert!(pinned.matches(&Fingerprint::parse(PIN).unwrap()));
    }

    #[test]
    fn native_link_rejects_bad_fields() {
        let bad_port = format!("bitfast://pair?ip=192.168.1.20&port=0&code={CODE}&fp={PIN}");
        assert!(matches!(
            parse(&bad_port).unwrap_err(),
            CoreError::BadRequest(_)
        ));

        let public_ip = format!("bitfast://pair?ip=8.8.8.8&port=47823&code={CODE}&fp={PIN}");
        assert!(matches!(
            parse(&public_ip).unwrap_err(),
            CoreError::BadRequest(_)
        ));

        let short_code = format!("bitfast://pair?ip=192.168.1.20&port=47823&code=ABC&fp={PIN}");
        assert!(matches!(
            parse(&short_code).unwrap_err(),
            CoreError::BadRequest(_)
        ));

        let short_pin = format!("bitfast://pair?ip=192.168.1.20&port=47823&code={CODE}&fp=abc");
        assert!(matches!(
            parse(&short_pin).unwrap_err(),
            CoreError::BadRequest(_)
        ));

        assert!(matches!(
            parse("bitfast://pair").unwrap_err(),
            CoreError::BadRequest(_)
        ));
    }

    #[test]
    fn browser_link_is_marked_unencrypted() {
        let payload = parse("http://192.168.1.20:47823/#p=ABCD-EFGH-JKMN").unwrap();
        assert_eq!(payload.transport, Transport::Browser);
        assert!(!payload.transport.is_encrypted());
        assert!(payload.fingerprint.is_none());
        assert_eq!(payload.pairing_code, "ABCDEFGHJKMN");
        assert_eq!(
            payload.to_link(),
            "http://192.168.1.20:47823/#p=ABCDEFGHJKMN"
        );
        assert!(payload.transport.label().contains("unencrypted"));
    }

    #[test]
    fn browser_link_rejects_missing_fragment_and_public_hosts() {
        assert!(matches!(
            parse("http://192.168.1.20:47823/").unwrap_err(),
            CoreError::BadRequest(_)
        ));
        assert!(matches!(
            parse("http://example.com:47823/#p=ABCD-EFGH-JKMN").unwrap_err(),
            CoreError::BadRequest(_)
        ));
        assert!(matches!(
            parse("http://192.168.1.20/#p=ABCD-EFGH-JKMN").unwrap_err(),
            CoreError::BadRequest(_)
        ));
    }

    #[test]
    fn unrelated_text_is_not_a_pairing_link() {
        assert!(matches!(
            parse("https://example.com").unwrap_err(),
            CoreError::BadRequest(_)
        ));
        assert!(matches!(
            parse("hello world").unwrap_err(),
            CoreError::BadRequest(_)
        ));
    }

    #[test]
    fn unknown_parameters_are_ignored() {
        let link =
            format!("bitfast://pair?v=2&ip=192.168.1.20&port=47823&code={CODE}&fp={PIN}&extra=1");
        let payload = parse(&link).unwrap();
        assert_eq!(payload.port, 47823);
    }
}
