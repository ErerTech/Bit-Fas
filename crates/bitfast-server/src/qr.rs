//! QR code rendering for the pairing link.
//!
//! The QR code is generated locally with a Rust crate: no third-party image
//! service, no CDN, and it works with the network cable unplugged from the
//! internet.

use bitfast_core::{CoreError, Result};
use qrcode::render::{svg, unicode};
use qrcode::{EcLevel, QrCode};

/// Build the URL a phone should open.
///
/// The pairing code lives in the URL *fragment*, which browsers never send to
/// the server. That keeps the code out of request logs while still letting the
/// phone client use it.
pub fn pairing_url(ip: &str, port: u16, pairing_code: &str) -> String {
    format!("http://{ip}:{port}/#p={pairing_code}")
}

/// Human-friendly URL without the secret, for "type this address" flows.
pub fn base_url(ip: &str, port: u16) -> String {
    format!("http://{ip}:{port}")
}

/// Render the pairing URL as an inline SVG (used by the desktop UI).
///
/// The crate renders a standalone XML document; the desktop UI injects this
/// string into the DOM, so only the `<svg>` element itself is returned.
pub fn qr_svg(link: &str) -> Result<String> {
    let code = QrCode::with_error_correction_level(link.as_bytes(), EcLevel::M)
        .map_err(|err| CoreError::Other(format!("could not build QR code: {err}")))?;
    let document = code
        .render::<svg::Color>()
        .min_dimensions(240, 240)
        .quiet_zone(true)
        .dark_color(svg::Color("#0b1220"))
        .light_color(svg::Color("#ffffff"))
        .build();
    match document.find("<svg") {
        Some(start) => Ok(document[start..].to_string()),
        None => Err(CoreError::Other(
            "QR renderer produced no <svg> element".to_string(),
        )),
    }
}

/// Render the pairing URL for a terminal (the headless dev host).
pub fn qr_terminal(link: &str) -> Result<String> {
    let code = QrCode::with_error_correction_level(link.as_bytes(), EcLevel::M)
        .map_err(|err| CoreError::Other(format!("could not build QR code: {err}")))?;
    Ok(code
        .render::<unicode::Dense1x2>()
        .dark_color(unicode::Dense1x2::Light)
        .light_color(unicode::Dense1x2::Dark)
        .build())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_url_keeps_the_code_in_the_fragment() {
        let url = pairing_url("192.168.1.20", 47823, "ABCD-EFGH-JKMN");
        assert_eq!(url, "http://192.168.1.20:47823/#p=ABCD-EFGH-JKMN");
        let (before, after) = url.split_once('#').unwrap();
        assert!(!before.contains("ABCD"));
        assert_eq!(after, "p=ABCD-EFGH-JKMN");
    }

    #[test]
    fn svg_is_a_self_contained_element() {
        let svg = qr_svg(&pairing_url("10.0.0.5", 47823, "TESTCODE1234")).unwrap();
        // The UI injects this string into the DOM, so it must start with the
        // element itself - no XML prolog, no wrapper.
        assert!(svg.starts_with("<svg"), "unexpected prefix: {}", &svg[..40]);
        assert!(svg.contains("viewBox"), "the SVG must scale with its box");
        assert!(svg.contains("path"), "the QR modules are drawn as a path");
        assert!(svg.ends_with("</svg>"));
    }

    #[test]
    fn terminal_rendering_is_multiline() {
        let art = qr_terminal("http://10.0.0.5:47823/#p=TESTCODE1234").unwrap();
        assert!(art.lines().count() > 5);
    }

    #[test]
    fn oversized_payloads_are_reported() {
        let huge = "x".repeat(5000);
        assert!(qr_svg(&huge).is_err());
    }
}
