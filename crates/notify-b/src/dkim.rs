//! DKIM signatures (RFC 6376): rsa-sha256 with relaxed/relaxed canonicalization. lettre signs too, but its
//! releases up to 0.11.26 do it with an `rsa` version that has a known vulnerability.
use base64::Engine;
use lettre::Message;
use lettre::message::header::{HeaderName, HeaderValue};
use rsa::Pkcs1v15Sign;
use sha2::{Digest, Sha256};

pub(crate) struct Dkim {
    pub selector: String,
    pub domain: String,
    pub key: rsa::PrivateKey,
    /// Names of the headers to sign, lowercase.
    pub headers: Vec<String>,
}

/// Runs of spaces and tabs become one space, trailing ones are dropped.
fn relaxed(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for c in line.trim_end_matches([' ', '\t']).chars() {
        if c != ' ' && c != '\t' {
            out.push(c);
        } else if !out.ends_with(' ') {
            out.push(' ');
        }
    }
    out
}

fn relaxed_body(body: &str) -> String {
    let lines: Vec<String> = body.split("\r\n").map(relaxed).collect();
    match lines.join("\r\n").trim_end_matches("\r\n") {
        "" => String::new(),
        body => format!("{body}\r\n"),
    }
}

/// `field` is one unfolded header line.
fn relaxed_header(field: &str) -> Option<String> {
    let (name, value) = field.split_once(':')?;
    let name = name.trim_end().to_ascii_lowercase();
    Some(format!("{name}:{}", relaxed(value).trim_start()))
}

/// Adds the `DKIM-Signature` header; `timestamp` in Unix seconds.
pub(crate) fn sign(message: &mut Message, dkim: &Dkim, timestamp: i64) -> anyhow::Result<()> {
    let b64 = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
    let raw = String::from_utf8(message.formatted())?;
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    let unfolded = head.replace("\r\n ", " ").replace("\r\n\t", "\t");
    let mut fields: Vec<String> = unfolded.split("\r\n").filter_map(relaxed_header).collect();

    let mut signed = String::new();
    for name in &dkim.headers {
        // Each listed name stands for the last field not signed yet; a missing one adds nothing (5.4.2).
        let prefix = format!("{name}:");
        if let Some(i) = fields.iter().rposition(|f| f.starts_with(&prefix)) {
            signed += &fields.remove(i);
            signed += "\r\n";
        }
    }
    let value = |signature: &str| {
        format!(
            "v=1; a=rsa-sha256; d={}; s={}; c=relaxed/relaxed; q=dns/txt; t={timestamp}; h={}; bh={}; b={signature}",
            dkim.domain,
            dkim.selector,
            dkim.headers.join(":"),
            b64(&Sha256::digest(relaxed_body(body))),
        )
    };
    signed += &relaxed_header(&format!("dkim-signature:{}", value(""))).unwrap_or_default();
    let signature = dkim
        .key
        .sign(Pkcs1v15Sign::new::<Sha256>(), &Sha256::digest(&signed))
        .map_err(|e| anyhow::anyhow!("DKIM signature: {e}"))?;
    message.headers_mut().insert_raw(HeaderValue::new(
        HeaderName::new_from_ascii_str("DKIM-Signature"),
        value(&b64(&signature)),
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The examples of RFC 6376, section 3.4.5.
    #[test]
    fn relaxed_canonicalization() {
        assert_eq!(relaxed_header("A: X").as_deref(), Some("a:X"));
        assert_eq!(relaxed_header("B : Y\t\tZ  ").as_deref(), Some("b:Y Z"));
        assert_eq!(relaxed_body(" C \r\nD \t E\r\n\r\n\r\n"), " C\r\nD E\r\n");
        // An empty body stays empty, a missing line end is added.
        assert_eq!(relaxed_body("\r\n\r\n"), "");
        assert_eq!(relaxed_body("x"), "x\r\n");
    }
}
