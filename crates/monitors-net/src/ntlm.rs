//! NTLMv2 messages for HTTP `Authorization: NTLM ...` (MS-NLMP). Upstream uses axios-ntlm
//! (`httpNtlm` in `server/util.ts`); only the three handshake messages are needed here.
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use hmac::{Hmac, KeyInit, Mac};
use md4::{Digest, Md4};

const SIGNATURE: &[u8; 8] = b"NTLMSSP\0";
/// UNICODE | OEM | REQUEST_TARGET | NTLM | ALWAYS_SIGN | EXTENDED_SESSIONSECURITY
const NEGOTIATE_FLAGS: u32 = 0x0008_8207;
/// UNICODE | REQUEST_TARGET | NTLM | ALWAYS_SIGN | EXTENDED_SESSIONSECURITY | TARGET_INFO
const AUTHENTICATE_FLAGS: u32 = 0x0088_8205;
/// NTLMSSP_NEGOTIATE_TARGET_INFO
const TARGET_INFO: u32 = 0x0080_0000;
const AV_EOL: u16 = 0;
const AV_TIMESTAMP: u16 = 7;

pub struct Credentials<'a> {
    pub user: &'a str,
    pub password: &'a str,
    pub domain: &'a str,
    pub workstation: &'a str,
}

fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn hmac_md5(key: &[u8], parts: &[&[u8]]) -> anyhow::Result<[u8; 16]> {
    let mut mac = Hmac::<md5::Md5>::new_from_slice(key)?;
    for p in parts {
        mac.update(p);
    }
    Ok(mac.finalize().into_bytes().into())
}

/// Type 1 message, without domain and workstation (as curl sends it).
pub fn negotiate() -> String {
    let mut m = SIGNATURE.to_vec();
    m.extend(1u32.to_le_bytes());
    m.extend(NEGOTIATE_FLAGS.to_le_bytes());
    // empty domain and workstation buffers pointing at the end of the message
    for _ in 0..2 {
        m.extend([0u8; 4]);
        m.extend(32u32.to_le_bytes());
    }
    format!("NTLM {}", STANDARD.encode(m))
}

/// Server challenge and target info from a Type 2 message (base64, as in `WWW-Authenticate`).
pub fn parse_challenge(b64: &str) -> anyhow::Result<([u8; 8], Vec<u8>)> {
    let bad = || anyhow::anyhow!("Invalid NTLM challenge");
    let m = STANDARD.decode(b64.trim()).map_err(|_| bad())?;
    if m.get(..8) != Some(SIGNATURE) || m.get(8..12) != Some(&2u32.to_le_bytes()) {
        return Err(bad());
    }
    let challenge: [u8; 8] = m
        .get(24..32)
        .and_then(|c| c.try_into().ok())
        .ok_or_else(bad)?;
    let flags = m
        .get(20..24)
        .map_or(0, |f| u32::from_le_bytes([f[0], f[1], f[2], f[3]]));
    // target info security buffer: length u16, allocated u16, offset u32; without the flag the
    // bytes there belong to the payload
    let target_info = match m.get(40..48).filter(|_| flags & TARGET_INFO != 0) {
        Some(b) => {
            let len = usize::from(u16::from_le_bytes([b[0], b[1]]));
            let off = u32::from_le_bytes([b[4], b[5], b[6], b[7]]) as usize;
            m.get(off..off + len).ok_or_else(bad)?.to_vec()
        }
        None => vec![],
    };
    Ok((challenge, target_info))
}

/// `MsvAvTimestamp` of the target info, when the server sent one.
fn server_timestamp(target_info: &[u8]) -> Option<[u8; 8]> {
    let mut rest = target_info;
    while let [id0, id1, len0, len1, tail @ ..] = rest {
        let id = u16::from_le_bytes([*id0, *id1]);
        let len = usize::from(u16::from_le_bytes([*len0, *len1]));
        let value = tail.get(..len)?;
        match id {
            AV_EOL => return None,
            AV_TIMESTAMP => return value.try_into().ok(),
            _ => rest = &tail[len..],
        }
    }
    None
}

/// (LMv2 response, NTLMv2 response) for a challenge. `time` is a Windows FILETIME.
fn responses(
    c: &Credentials<'_>,
    challenge: &[u8; 8],
    target_info: &[u8],
    time: [u8; 8],
    nonce: [u8; 8],
) -> anyhow::Result<(Vec<u8>, Vec<u8>)> {
    let nt_hash = Md4::digest(utf16(c.password));
    let v2_hash = hmac_md5(&nt_hash, &[&utf16(&(c.user.to_uppercase() + c.domain))])?;
    let mut blob = vec![1, 1, 0, 0, 0, 0, 0, 0];
    blob.extend(time);
    blob.extend(nonce);
    blob.extend([0u8; 4]);
    blob.extend(target_info);
    blob.extend([0u8; 4]);
    let mut nt = hmac_md5(&v2_hash, &[challenge, &blob])?.to_vec();
    nt.extend(blob);
    let mut lm = hmac_md5(&v2_hash, &[challenge, &nonce])?.to_vec();
    lm.extend(nonce);
    Ok((lm, nt))
}

/// Type 3 message answering the Type 2 message `challenge_b64`.
pub fn authenticate(c: &Credentials<'_>, challenge_b64: &str) -> anyhow::Result<String> {
    let (challenge, target_info) = parse_challenge(challenge_b64)?;
    let server_time = server_timestamp(&target_info);
    // 100 ns ticks since 1601-01-01
    let now = (chrono::Utc::now().timestamp_millis() + 11_644_473_600_000) * 10_000;
    let (mut lm, nt) = responses(
        c,
        &challenge,
        &target_info,
        server_time.unwrap_or(now.to_le_bytes()),
        rand::random(),
    )?;
    if server_time.is_some() {
        // MS-NLMP 3.1.5.1.2: no LMv2 response when the server supplied a timestamp
        lm = vec![0; 24];
    }
    let payload = [
        lm,
        nt,
        utf16(c.domain),
        utf16(c.user),
        utf16(c.workstation),
        vec![], // session key
    ];
    let mut m = SIGNATURE.to_vec();
    m.extend(3u32.to_le_bytes());
    let mut offset = 64usize;
    for p in &payload {
        let len = u16::try_from(p.len()).map_err(|_| anyhow::anyhow!("NTLM field too long"))?;
        m.extend(len.to_le_bytes());
        m.extend(len.to_le_bytes());
        m.extend((offset as u32).to_le_bytes());
        offset += p.len();
    }
    m.extend(AUTHENTICATE_FLAGS.to_le_bytes());
    for p in payload {
        m.extend(p);
    }
    Ok(format!("NTLM {}", STANDARD.encode(m)))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    /// Target info of the MS-NLMP 4.2.4 examples: NetBIOS domain "Domain", computer "Server".
    pub fn target_info() -> Vec<u8> {
        let mut t = vec![2, 0, 12, 0];
        t.extend(utf16("Domain"));
        t.extend([1, 0, 12, 0]);
        t.extend(utf16("Server"));
        t.extend([0u8; 4]);
        t
    }

    /// Type 2 message with the given challenge and target info.
    pub fn challenge_message(challenge: [u8; 8], target_info: &[u8]) -> String {
        let mut m = SIGNATURE.to_vec();
        m.extend(2u32.to_le_bytes());
        m.extend([0u8; 8]); // target name
        m.extend(AUTHENTICATE_FLAGS.to_le_bytes());
        m.extend(challenge);
        m.extend([0u8; 8]);
        m.extend((target_info.len() as u16).to_le_bytes());
        m.extend((target_info.len() as u16).to_le_bytes());
        m.extend(48u32.to_le_bytes());
        m.extend(target_info);
        STANDARD.encode(m)
    }

    /// Fields of a Type 3 message: (lm, nt, domain, user, workstation).
    pub fn parse_authenticate(header: &str) -> Option<[Vec<u8>; 5]> {
        let m = STANDARD.decode(header.strip_prefix("NTLM ")?).ok()?;
        if m.get(..8)? != SIGNATURE || m.get(8..12)? != 3u32.to_le_bytes() {
            return None;
        }
        let field = |at: usize| {
            let len = usize::from(u16::from_le_bytes([m[at], m[at + 1]]));
            let off = u32::from_le_bytes([m[at + 4], m[at + 5], m[at + 6], m[at + 7]]) as usize;
            m.get(off..off + len).map(<[u8]>::to_vec)
        };
        Some([field(12)?, field(20)?, field(28)?, field(36)?, field(44)?])
    }

    /// Whether the NTLMv2 response of a Type 3 message proves knowledge of the password.
    pub fn response_matches(c: &Credentials<'_>, challenge: &[u8; 8], nt: &[u8]) -> bool {
        let Some((proof, blob)) = nt.split_at_checked(16) else {
            return false;
        };
        let v2_hash = hmac_md5(
            &Md4::digest(utf16(c.password)),
            &[&utf16(&(c.user.to_uppercase() + c.domain))],
        )
        .unwrap();
        hmac_md5(&v2_hash, &[challenge, blob]).unwrap() == proof
    }

    const CREDS: Credentials<'static> = Credentials {
        user: "User",
        password: "Password",
        domain: "Domain",
        workstation: "COMPUTER",
    };

    // MS-NLMP 4.2.4 (NTLMv2 authentication) test vectors
    #[test]
    fn spec_vectors() {
        let challenge = [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef];
        let (lm, nt) = responses(&CREDS, &challenge, &target_info(), [0; 8], [0xaa; 8]).unwrap();
        assert_eq!(hex(&lm), "86c35097ac9cec102554764a57cccc19aaaaaaaaaaaaaaaa");
        assert_eq!(hex(&nt[..16]), "68cd0ab851e51c96aabc927bebef6a1c");
    }

    #[test]
    fn negotiate_message() {
        let m = STANDARD
            .decode(negotiate().strip_prefix("NTLM ").unwrap())
            .unwrap();
        assert_eq!(&m[..8], SIGNATURE);
        assert_eq!(m[8..12], 1u32.to_le_bytes());
        assert_eq!(m.len(), 32);
    }

    #[test]
    fn authenticate_message() {
        let challenge = [7u8; 8];
        let header = authenticate(&CREDS, &challenge_message(challenge, &target_info())).unwrap();
        let [lm, nt, domain, user, workstation] = parse_authenticate(&header).unwrap();
        assert_eq!(lm.len(), 24);
        assert!(response_matches(&CREDS, &challenge, &nt));
        assert_eq!(domain, utf16("Domain"));
        assert_eq!(user, utf16("User"));
        assert_eq!(workstation, utf16("COMPUTER"));

        // a server timestamp is echoed in the blob and replaces the LMv2 response
        let mut info = vec![7, 0, 8, 0];
        info.extend([9u8; 8]);
        info.extend([0u8; 4]);
        let header = authenticate(&CREDS, &challenge_message(challenge, &info)).unwrap();
        let [lm, nt, ..] = parse_authenticate(&header).unwrap();
        assert_eq!(lm, vec![0; 24]);
        assert_eq!(nt[24..32], [9u8; 8]);
        assert!(response_matches(&CREDS, &challenge, &nt));

        assert!(authenticate(&CREDS, "bm9wZQ==").is_err());
    }
}
