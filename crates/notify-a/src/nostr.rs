//! Notification provider `nostr`. Upstream: server/notification-providers/nostr.js
//! NIP-17 kind-14 DMs, gift-wrapped per NIP-59 (seal kind 13, wrap kind 1059 from a throwaway key) with NIP-44 v2
//! encryption and BIP-340 signatures, published to each relay over a websocket (NIP-42 auth when a relay asks).
//! Pure Rust (k256, chacha20, hkdf) because the nostr crates need libsecp256k1 (C), which ADR-008 rules out.
use std::time::Duration;

use anyhow::{anyhow, bail, ensure};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use chacha20::ChaCha20;
use chacha20::cipher::{KeyIvInit, StreamCipher};
use futures::{SinkExt, StreamExt};
use hkdf::Hkdf;
use hmac::{Hmac, KeyInit, Mac};
use k256::schnorr::{SigningKey, VerifyingKey};
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::cfg_str;
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;

/// Connect and per-`OK` timeout (nostr-tools also times both out).
const TIMEOUT: Duration = Duration::from_secs(10);
/// NIP-59 backdates seal and wrap timestamps by up to two days.
const TWO_DAYS: i64 = 2 * 24 * 60 * 60;

pub struct Nostr;

#[async_trait]
impl Notifier for Nostr {
    fn id(&self) -> &'static str {
        "nostr"
    }
    fn name(&self) -> &'static str {
        "Nostr"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::textarea("relays", "Nostr relays")
                .required()
                .placeholder("wss://127.0.0.1:7777/")
                .help("One relay URL per line"),
            Field::password("sender", "Sender Private Key (nsec)").required(),
            Field::textarea("recipients", "Recipients Public Keys (npub)")
                .required()
                .placeholder("npub123...\nnpub789...")
                .help("npub format, one per line"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        // Unlike upstream, the sender key is not echoed in the error (it is a secret).
        let sender = decode_key(cfg_str(config, "sender").trim(), "nsec")
            .and_then(|k| k.ok_or_else(|| anyhow!("not an nsec")))
            .and_then(|k| Ok(SigningKey::from_slice(&k)?))
            .map_err(|e| anyhow!("Failed to decode private key for sender: {e}"))?;
        let recipients = cfg_str(config, "recipients");
        let mut events = Vec::new();
        let now = chrono::Utc::now().timestamp();
        // Unlike upstream, the entry is named by its line number: a pasted nsec must not end up in the error.
        for (n, r) in lines(&recipients).enumerate() {
            let n = n + 1;
            let key = decode_key(r, "npub")
                .and_then(|k| k.ok_or_else(|| anyhow!("Recipient #{n} is not an npub")))
                .map_err(|e| anyhow!("Error decoding recipient #{n}: Error: {e}"))?;
            let wrap = gift_wrap(&ctx.msg, &sender, &key, now)
                .map_err(|e| anyhow!("Failed to create gift-wrapped event for recipient: {e}"))?;
            events.push(wrap);
        }
        ensure!(!events.is_empty(), "No recipients configured.");

        let relays = cfg_str(config, "relays");
        let relays: Vec<&str> = lines(&relays).collect();
        let mut ok = 0;
        // Unlike upstream, a relay that cannot be reached counts as failed instead of aborting the whole send.
        for url in &relays {
            match publish_all(url, &events, &sender).await {
                Ok(()) => ok += 1,
                Err(e) => tracing::warn!("Failed to publish event to {url}: {e:#}"),
            }
        }
        ensure!(ok > 0, "Failed to connect to any relays.");
        Ok(format!("{ok}/{} relays connected.", relays.len()))
    }
}

/// Non-blank trimmed lines (textareas may send `\r\n` and a trailing newline).
fn lines(s: &str) -> impl Iterator<Item = &str> {
    s.lines().map(str::trim).filter(|l| !l.is_empty())
}

/// NIP-19 bech32 key with prefix `hrp`, or 64 hex characters. `Ok(None)`: a different bech32 prefix.
fn decode_key(s: &str, hrp: &str) -> anyhow::Result<Option<[u8; 32]>> {
    let bytes = if s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
        hex::decode(s)?
    } else {
        let (h, data) = bech32::decode(s)?;
        if !h.as_str().eq_ignore_ascii_case(hrp) {
            return Ok(None);
        }
        data
    };
    let key = bytes
        .try_into()
        .map_err(|_| anyhow!("invalid key length"))?;
    Ok(Some(key))
}

// ---- NIP-01 events ----

/// NIP-01 event id: sha256 of `[0, pubkey, created_at, kind, tags, content]`.
fn event_id(pubkey: &str, created_at: i64, kind: u16, tags: &Value, content: &str) -> [u8; 32] {
    let ser = json!([0, pubkey, created_at, kind, tags, content]).to_string();
    Sha256::digest(ser.as_bytes()).into()
}

/// Signed event (`finalizeEvent`).
fn finalize(
    sk: &SigningKey,
    kind: u16,
    created_at: i64,
    tags: Value,
    content: &str,
) -> anyhow::Result<Value> {
    let pubkey = hex::encode(sk.verifying_key().to_bytes());
    let id = event_id(&pubkey, created_at, kind, &tags, content);
    // BIP-340 over the 32-byte id itself (`Signer::sign` would hash it again).
    let sig = sk.sign_raw(&id, &rand::random())?;
    Ok(json!({
        "id": hex::encode(id), "pubkey": pubkey, "created_at": created_at, "kind": kind,
        "tags": tags, "content": content, "sig": hex::encode(sig.to_bytes()),
    }))
}

// ---- NIP-59 gift wrap ----

/// nostr-tools `nip59.wrapEvent` of a kind-14 DM: rumor (unsigned) -> seal (kind 13, sender) -> wrap (kind 1059).
fn gift_wrap(
    msg: &str,
    sender: &SigningKey,
    recipient: &[u8; 32],
    now: i64,
) -> anyhow::Result<Value> {
    let rpk = hex::encode(recipient);
    let spk = hex::encode(sender.verifying_key().to_bytes());
    let tags = json!([["p", rpk]]);
    let id = hex::encode(event_id(&spk, now, 14, &tags, msg));
    let rumor = json!({"kind": 14, "created_at": now, "tags": tags, "content": msg, "pubkey": spk, "id": id});
    let seal_content = encrypt(
        &conversation_key(sender, recipient)?,
        &rumor.to_string(),
        rand::random(),
    )?;
    let seal = finalize(sender, 13, random_now(now), json!([]), &seal_content)?;
    let ephemeral = SigningKey::from_slice(&rand::random::<[u8; 32]>())?;
    let wrap_content = encrypt(
        &conversation_key(&ephemeral, recipient)?,
        &seal.to_string(),
        rand::random(),
    )?;
    finalize(
        &ephemeral,
        1059,
        random_now(now),
        json!([["p", rpk]]),
        &wrap_content,
    )
}

fn random_now(now: i64) -> i64 {
    now - rand::random_range(0..=TWO_DAYS)
}

// ---- NIP-44 v2 ----

fn conversation_key(sk: &SigningKey, pubkey: &[u8; 32]) -> anyhow::Result<[u8; 32]> {
    let pk = VerifyingKey::from_slice(pubkey)?;
    let shared = k256::ecdh::diffie_hellman(sk.as_nonzero_scalar(), pk.as_affine());
    let (prk, _) = Hkdf::<Sha256>::extract(Some(b"nip44-v2"), shared.raw_secret_bytes());
    Ok(prk.into())
}

/// (chacha key, chacha nonce, hmac key) for one message nonce.
fn message_keys(ck: &[u8; 32], nonce: &[u8; 32]) -> anyhow::Result<([u8; 32], [u8; 12], [u8; 32])> {
    let mut okm = [0u8; 76];
    Hkdf::<Sha256>::from_prk(ck)
        .map_err(|_| anyhow!("invalid conversation key"))?
        .expand(nonce, &mut okm)
        .map_err(|_| anyhow!("hkdf expand failed"))?;
    let mut keys = ([0u8; 32], [0u8; 12], [0u8; 32]);
    keys.0.copy_from_slice(&okm[..32]);
    keys.1.copy_from_slice(&okm[32..44]);
    keys.2.copy_from_slice(&okm[44..]);
    Ok(keys)
}

fn calc_padded_len(len: usize) -> usize {
    if len <= 32 {
        return 32;
    }
    let next_power = 1usize << (usize::BITS - (len - 1).leading_zeros());
    let chunk = if next_power <= 256 {
        32
    } else {
        next_power / 8
    };
    chunk * ((len - 1) / chunk + 1)
}

fn hmac_aad(key: &[u8; 32], nonce: &[u8], ciphertext: &[u8]) -> anyhow::Result<Hmac<Sha256>> {
    let mut mac =
        <Hmac<Sha256> as KeyInit>::new_from_slice(key).map_err(|_| anyhow!("invalid hmac key"))?;
    mac.update(nonce);
    mac.update(ciphertext);
    Ok(mac)
}

fn chacha(key: &[u8; 32], nonce: &[u8; 12], buf: &mut [u8]) -> anyhow::Result<()> {
    ChaCha20::new_from_slices(key, nonce)
        .map_err(|_| anyhow!("invalid chacha key"))?
        .apply_keystream(buf);
    Ok(())
}

fn encrypt(ck: &[u8; 32], plaintext: &str, nonce: [u8; 32]) -> anyhow::Result<String> {
    let len = plaintext.len();
    ensure!((1..=65535).contains(&len), "invalid plaintext length");
    let (key, chacha_nonce, hmac_key) = message_keys(ck, &nonce)?;
    let mut padded = vec![0u8; 2 + calc_padded_len(len)];
    padded[..2].copy_from_slice(&u16::try_from(len)?.to_be_bytes());
    padded[2..2 + len].copy_from_slice(plaintext.as_bytes());
    chacha(&key, &chacha_nonce, &mut padded)?;
    let mac = hmac_aad(&hmac_key, &nonce, &padded)?
        .finalize()
        .into_bytes();
    let mut out = Vec::with_capacity(1 + 32 + padded.len() + 32);
    out.push(2);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&padded);
    out.extend_from_slice(&mac);
    Ok(B64.encode(out))
}

#[cfg(test)]
fn decrypt(ck: &[u8; 32], payload: &str) -> anyhow::Result<String> {
    ensure!(
        !payload.is_empty() && !payload.starts_with('#'),
        "unknown version"
    );
    ensure!(
        (132..=87472).contains(&payload.len()),
        "invalid payload size"
    );
    let data = B64.decode(payload)?;
    ensure!((99..=65603).contains(&data.len()), "invalid data size");
    ensure!(data[0] == 2, "unknown version {}", data[0]);
    let (nonce, rest) = data[1..].split_at(32);
    let (ciphertext, mac) = rest.split_at(rest.len() - 32);
    let nonce: [u8; 32] = nonce.try_into()?;
    let (key, chacha_nonce, hmac_key) = message_keys(ck, &nonce)?;
    hmac_aad(&hmac_key, &nonce, ciphertext)?
        .verify_slice(mac)
        .map_err(|_| anyhow!("invalid MAC"))?;
    let mut padded = ciphertext.to_vec();
    chacha(&key, &chacha_nonce, &mut padded)?;
    let len = usize::from(u16::from_be_bytes([padded[0], padded[1]]));
    ensure!(
        len > 0 && padded.len() == 2 + calc_padded_len(len),
        "invalid padding"
    );
    Ok(String::from_utf8(padded[2..2 + len].to_vec())?)
}

// ---- relay client ----

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Send `[verb, event]` and wait for the relay's `OK` for that id, remembering any NIP-42 challenge seen meanwhile.
async fn publish(
    ws: &mut Ws,
    challenge: &mut Option<String>,
    verb: &str,
    event: &Value,
) -> anyhow::Result<()> {
    timeout(
        TIMEOUT,
        ws.send(Message::text(json!([verb, event]).to_string())),
    )
    .await
    .map_err(|_| anyhow!("send timed out"))??;
    let id = event["id"].as_str();
    let wait = async {
        while let Some(msg) = ws.next().await {
            let Message::Text(text) = msg? else { continue };
            let Ok(Value::Array(a)) = serde_json::from_str::<Value>(&text) else {
                continue;
            };
            match a.first().and_then(Value::as_str) {
                Some("AUTH") => *challenge = a.get(1).and_then(Value::as_str).map(str::to_owned),
                Some("OK") if a.get(1).and_then(Value::as_str) == id => {
                    if a.get(2) == Some(&Value::Bool(true)) {
                        return Ok(());
                    }
                    bail!("{}", a.get(3).and_then(Value::as_str).unwrap_or("rejected"));
                }
                _ => {}
            }
        }
        bail!("relay closed the connection")
    };
    timeout(TIMEOUT, wait)
        .await
        .map_err(|_| anyhow!("publish timed out"))?
}

/// Upstream's per-relay flow, generalised: publish each event; if one is rejected after the relay sent a
/// NIP-42 challenge (at any point), authenticate once (kind 22242) and retry that event only.
async fn publish_all(url: &str, events: &[Value], sender: &SigningKey) -> anyhow::Result<()> {
    let (mut ws, _) = timeout(TIMEOUT, tokio_tungstenite::connect_async(url))
        .await
        .map_err(|_| anyhow!("connection timed out"))??;
    let mut challenge = None;
    let res = async {
        let mut authed = false;
        for e in events {
            match publish(&mut ws, &mut challenge, "EVENT", e).await {
                Ok(()) => {}
                Err(err) => {
                    let Some(c) = challenge.clone().filter(|_| !authed) else {
                        return Err(err);
                    };
                    let now = chrono::Utc::now().timestamp();
                    let auth = finalize(
                        sender,
                        22242,
                        now,
                        json!([["relay", url], ["challenge", c]]),
                        "",
                    )?;
                    publish(&mut ws, &mut challenge, "AUTH", &auth).await?;
                    authed = true;
                    publish(&mut ws, &mut challenge, "EVENT", e).await?;
                }
            }
        }
        anyhow::Ok(())
    }
    .await;
    // Best effort; a stuck socket is simply dropped.
    let _ = timeout(TIMEOUT, ws.close(None)).await;
    res
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use axum::extract::ws::{Message as AxMsg, WebSocket, WebSocketUpgrade};
    use serde::Deserialize;

    use super::*;
    use crate::test_util::*;

    const VECTORS: &str = include_str!("nostr_nip44_vectors.json");

    fn h32(s: &str) -> [u8; 32] {
        hex::decode(s).unwrap().try_into().unwrap()
    }
    fn sk(s: &str) -> SigningKey {
        SigningKey::from_slice(&hex::decode(s).unwrap()).unwrap()
    }
    fn pk(k: &SigningKey) -> [u8; 32] {
        k.verifying_key().to_bytes().into()
    }

    #[derive(Deserialize)]
    struct Vectors {
        valid: Valid,
        invalid: Invalid,
    }
    #[derive(Deserialize)]
    struct Valid {
        get_conversation_key: Vec<ConvKey>,
        get_message_keys: MsgKeys,
        calc_padded_len: Vec<(usize, usize)>,
        encrypt_decrypt: Vec<EncDec>,
    }
    #[derive(Deserialize)]
    struct Invalid {
        get_conversation_key: Vec<ConvKey>,
        decrypt: Vec<BadDecrypt>,
    }
    #[derive(Deserialize)]
    struct ConvKey {
        sec1: String,
        pub2: String,
        #[serde(default)]
        conversation_key: String,
    }
    #[derive(Deserialize)]
    struct MsgKeys {
        conversation_key: String,
        keys: Vec<MsgKey>,
    }
    #[derive(Deserialize)]
    struct MsgKey {
        nonce: String,
        chacha_key: String,
        chacha_nonce: String,
        hmac_key: String,
    }
    #[derive(Deserialize)]
    struct EncDec {
        sec1: String,
        sec2: String,
        conversation_key: String,
        nonce: String,
        plaintext: String,
        payload: String,
    }
    #[derive(Deserialize)]
    struct BadDecrypt {
        conversation_key: String,
        payload: String,
        note: String,
    }

    fn vectors() -> Vectors {
        serde_json::from_str(VECTORS).unwrap()
    }

    #[test]
    fn nip44_conversation_keys() {
        let v = vectors();
        for c in &v.valid.get_conversation_key {
            let ck = conversation_key(&sk(&c.sec1), &h32(&c.pub2)).unwrap();
            assert_eq!(hex::encode(ck), c.conversation_key);
        }
        for c in &v.invalid.get_conversation_key {
            let r = SigningKey::from_slice(&hex::decode(&c.sec1).unwrap())
                .map_err(anyhow::Error::from)
                .and_then(|s| conversation_key(&s, &h32(&c.pub2)));
            assert!(r.is_err(), "{}", c.sec1);
        }
    }

    #[test]
    fn nip44_message_keys_and_padding() {
        let v = vectors();
        let ck = h32(&v.valid.get_message_keys.conversation_key);
        for k in &v.valid.get_message_keys.keys {
            let (key, nonce, mac) = message_keys(&ck, &h32(&k.nonce)).unwrap();
            assert_eq!(
                (hex::encode(key), hex::encode(nonce), hex::encode(mac)),
                (
                    k.chacha_key.clone(),
                    k.chacha_nonce.clone(),
                    k.hmac_key.clone()
                )
            );
        }
        for &(len, padded) in &v.valid.calc_padded_len {
            assert_eq!(calc_padded_len(len), padded, "{len}");
        }
    }

    #[test]
    fn nip44_encrypt_decrypt() {
        let v = vectors();
        for e in &v.valid.encrypt_decrypt {
            let ck = conversation_key(&sk(&e.sec1), &pk(&sk(&e.sec2))).unwrap();
            assert_eq!(hex::encode(ck), e.conversation_key);
            assert_eq!(
                encrypt(&ck, &e.plaintext, h32(&e.nonce)).unwrap(),
                e.payload
            );
            assert_eq!(decrypt(&ck, &e.payload).unwrap(), e.plaintext);
        }
        for d in &v.invalid.decrypt {
            assert!(
                decrypt(&h32(&d.conversation_key), &d.payload).is_err(),
                "{}",
                d.note
            );
        }
        assert!(encrypt(&[1; 32], "", [0; 32]).is_err());
    }

    #[test]
    fn bip340_vectors() {
        // bitcoin/bips bip-0340/test-vectors.csv, indices 0-2: (secret key, public key, aux_rand, message, signature).
        let rows = [
            (
                "0000000000000000000000000000000000000000000000000000000000000003",
                "F9308A019258C31049344F85F89D5229B531C845836F99B08601F113BCE036F9",
                "0000000000000000000000000000000000000000000000000000000000000000",
                "0000000000000000000000000000000000000000000000000000000000000000",
                "E907831F80848D1069A5371B402410364BDF1C5F8307B0084C55F1CE2DCA821525F66A4A85EA8B71E482A74F382D2CE5EBEEE8FDB2172F477DF4900D310536C0",
            ),
            (
                "B7E151628AED2A6ABF7158809CF4F3C762E7160F38B4DA56A784D9045190CFEF",
                "DFF1D77F2A671C5F36183726DB2341BE58FEAE1DA2DECED843240F7B502BA659",
                "0000000000000000000000000000000000000000000000000000000000000001",
                "243F6A8885A308D313198A2E03707344A4093822299F31D0082EFA98EC4E6C89",
                "6896BD60EEAE296DB48A229FF71DFE071BDE413E6D43F917DC8DCF8C78DE33418906D11AC976ABCCB20B091292BFF4EA897EFCB639EA871CFA95F6DE339E4B0A",
            ),
            (
                "C90FDAA22168C234C4C6628B80DC1CD129024E088A67CC74020BBEA63B14E5C9",
                "DD308AFEC5777E13121FA72B9CC1B7CC0139715309B086C960E18FD969774EB8",
                "C87AA53824B4D7AE2EB035A2B5BBBCCC080E76CDC6D1692C4B0B62D798E6D906",
                "7E2D58D8B3BCDF1ABADEC7829054F90DDA9805AAB56C77333024B9D0A508B75C",
                "5831AAEED7B44BB74E5EAB94BA9D4294C49BCF2A60728D8B4C200F50DD313C1BAB745879A5AD954A72C45A91C3A51D3C7ADEA98D82F8481E0E1E03674A6F3FB7",
            ),
        ];
        for (sec, pubkey, aux, msg, sig) in rows {
            let k = sk(sec);
            assert_eq!(hex::encode_upper(pk(&k)), pubkey);
            let s = k.sign_raw(&h32(msg), &h32(aux)).unwrap();
            assert_eq!(hex::encode_upper(s.to_bytes()), sig);
            k.verifying_key().verify_raw(&h32(msg), &s).unwrap();
        }
    }

    #[test]
    fn event_id_and_signature() {
        let tags = json!([["p", "ab"]]);
        // NIP-01 serialization checked against a hand-written literal (escapes, no whitespace).
        assert_eq!(
            event_id("cd", 1, 14, &tags, "a \"q\"\n/é"),
            <[u8; 32]>::from(Sha256::digest(
                r#"[0,"cd",1,14,[["p","ab"]],"a \"q\"\n/é"]"#.as_bytes()
            ))
        );
        let k = sk("0000000000000000000000000000000000000000000000000000000000000003");
        let e = finalize(&k, 1, 1700000000, tags, "hi").unwrap();
        assert_eq!(e["pubkey"], hex::encode(pk(&k)));
        let id = h32(e["id"].as_str().unwrap());
        assert_eq!(
            id,
            event_id(
                e["pubkey"].as_str().unwrap(),
                1700000000,
                1,
                &e["tags"],
                "hi"
            )
        );
        let sig = k256::schnorr::Signature::try_from(
            hex::decode(e["sig"].as_str().unwrap()).unwrap().as_slice(),
        )
        .unwrap();
        k.verifying_key().verify_raw(&id, &sig).unwrap();
    }

    /// Verifies id and signature of a signed event and decrypts its content for `recipient`.
    fn open(ev: &Value, recipient: &SigningKey) -> Value {
        let pubkey = ev["pubkey"].as_str().unwrap();
        let id = event_id(
            pubkey,
            ev["created_at"].as_i64().unwrap(),
            ev["kind"].as_u64().unwrap() as u16,
            &ev["tags"],
            ev["content"].as_str().unwrap(),
        );
        assert_eq!(hex::encode(id), ev["id"]);
        let sig = k256::schnorr::Signature::try_from(
            hex::decode(ev["sig"].as_str().unwrap()).unwrap().as_slice(),
        )
        .unwrap();
        VerifyingKey::from_slice(&h32(pubkey))
            .unwrap()
            .verify_raw(&id, &sig)
            .unwrap();
        let ck = conversation_key(recipient, &h32(pubkey)).unwrap();
        serde_json::from_str(&decrypt(&ck, ev["content"].as_str().unwrap()).unwrap()).unwrap()
    }

    #[test]
    fn gift_wrap_round_trip() {
        let sender = sk("0000000000000000000000000000000000000000000000000000000000000001");
        let recipient = sk("0000000000000000000000000000000000000000000000000000000000000002");
        let now = 1_700_000_000;
        let wrap = gift_wrap(
            "[My Site] [🔴 Down] beat msg",
            &sender,
            &pk(&recipient),
            now,
        )
        .unwrap();
        let rpk = hex::encode(pk(&recipient));
        assert_eq!(
            (wrap["kind"].clone(), wrap["tags"].clone()),
            (json!(1059), json!([["p", rpk]]))
        );
        assert_ne!(wrap["pubkey"], hex::encode(pk(&sender)));
        let seal = open(&wrap, &recipient);
        assert_eq!(
            (seal["kind"].clone(), seal["tags"].clone()),
            (json!(13), json!([]))
        );
        assert_eq!(seal["pubkey"], hex::encode(pk(&sender)));
        for t in [&wrap["created_at"], &seal["created_at"]] {
            assert!((now - TWO_DAYS..=now).contains(&t.as_i64().unwrap()));
        }
        let rumor = open(&seal, &recipient);
        assert_eq!(rumor["kind"], 14);
        assert_eq!(rumor["content"], "[My Site] [🔴 Down] beat msg");
        assert_eq!(rumor["pubkey"], seal["pubkey"]);
        assert_eq!(rumor["created_at"], now);
        assert_eq!(rumor["tags"], json!([["p", rpk]]));
        assert!(rumor.get("sig").is_none());
    }

    #[test]
    fn decodes_nip19_and_hex_keys() {
        // NIP-19 examples.
        let npub = "npub10elfcs4fr0l0r8af98jlmgdh9c8tcxjvz9qkw038js35mp4dma8qzvjptg";
        let nsec = "nsec1vl029mgpspedva04g90vltkh6fvh240zqtv9k0t9af8935ke9laqsnlfe5";
        let pub_hex = "7e7e9c42a91bfef19fa929e5fda1b72e0ebc1a4c1141673e2794234d86addf4e";
        let sec_hex = "67dea2ed018072d675f5415ecfaed7d2597555e202d85b3d65ea4e58d2d92ffa";
        assert_eq!(decode_key(npub, "npub").unwrap(), Some(h32(pub_hex)));
        assert_eq!(decode_key(pub_hex, "npub").unwrap(), Some(h32(pub_hex)));
        assert_eq!(
            decode_key(&npub.to_uppercase(), "npub").unwrap(),
            Some(h32(pub_hex))
        );
        assert_eq!(decode_key(nsec, "nsec").unwrap(), Some(h32(sec_hex)));
        assert_eq!(decode_key(nsec, "npub").unwrap(), None);
        assert!(decode_key("npub1xyz", "npub").is_err());
    }

    #[tokio::test]
    async fn bad_keys() {
        let ctx = test_ctx();
        let e = Nostr
            .send(
                &cfg(
                    json!({"relays": "ws://127.0.0.1:1", "sender": "nsec1bad", "recipients": "x"}),
                ),
                &ctx,
            )
            .await
            .unwrap_err()
            .to_string();
        assert!(
            e.starts_with("Failed to decode private key for sender: "),
            "{e}"
        );
        assert!(!e.contains("nsec1bad"));
        let nsec = "nsec1vl029mgpspedva04g90vltkh6fvh240zqtv9k0t9af8935ke9laqsnlfe5";
        let e = Nostr
            .send(
                &cfg(json!({"relays": "ws://127.0.0.1:1", "sender": nsec, "recipients": nsec})),
                &ctx,
            )
            .await
            .unwrap_err()
            .to_string();
        assert_eq!(
            e,
            "Error decoding recipient #1: Error: Recipient #1 is not an npub"
        );
        assert!(!e.contains("nsec1"));
    }

    /// Mock relay on ws://127.0.0.1. With `auth`, it sends an AUTH challenge and rejects events until authenticated.
    async fn relay(auth: bool) -> (String, Arc<Mutex<Vec<Value>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        let app = axum::Router::new().route(
            "/",
            axum::routing::get(move |ws: WebSocketUpgrade| async move {
                ws.on_upgrade(move |sock| serve(sock, s, auth))
            }),
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        (url, seen)
    }

    async fn serve(mut sock: WebSocket, seen: Arc<Mutex<Vec<Value>>>, auth: bool) {
        let send = |v: Value| AxMsg::Text(v.to_string().into());
        let mut authed = !auth;
        if auth {
            sock.send(send(json!(["AUTH", "chal"]))).await.unwrap();
        }
        while let Some(Ok(AxMsg::Text(t))) = sock.recv().await {
            let v: Value = serde_json::from_str(&t).unwrap();
            let id = v[1]["id"].clone();
            let reply = match v[0].as_str() {
                Some("AUTH") => {
                    authed =
                        v[1]["kind"] == 22242 && v[1]["tags"][1] == json!(["challenge", "chal"]);
                    json!(["OK", id, authed, ""])
                }
                _ if authed => {
                    seen.lock().unwrap().push(v[1].clone());
                    json!(["OK", id, true, ""])
                }
                _ => json!(["OK", id, false, "auth-required: please authenticate"]),
            };
            sock.send(send(json!(["NOTICE", "hi"]))).await.unwrap();
            sock.send(send(reply)).await.unwrap();
        }
    }

    #[tokio::test]
    async fn publishes_to_relays() {
        let (plain, plain_seen) = relay(false).await;
        let (authed, authed_seen) = relay(true).await;
        let dead = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            format!("ws://{}/", l.local_addr().unwrap())
        };
        let recipients = [
            sk("0000000000000000000000000000000000000000000000000000000000000002"),
            sk("0000000000000000000000000000000000000000000000000000000000000003"),
        ];
        let c = cfg(json!({
            "relays": format!("{plain}\r\n{authed}\n{dead}\n"),
            "sender": "nsec1vl029mgpspedva04g90vltkh6fvh240zqtv9k0t9af8935ke9laqsnlfe5",
            "recipients": format!("{}\n{}", hex::encode(pk(&recipients[0])), hex::encode(pk(&recipients[1]))),
        }));
        assert_eq!(
            Nostr.send(&c, &test_ctx()).await.unwrap(),
            "2/3 relays connected."
        );
        for seen in [plain_seen, authed_seen] {
            let seen = seen.lock().unwrap();
            assert_eq!(seen.len(), 2);
            for (ev, r) in seen.iter().zip(&recipients) {
                assert_eq!(open(&open(ev, r), r)["content"], "Test message");
            }
        }

        let c = cfg(json!({"relays": dead, "sender": c["sender"], "recipients": c["recipients"]}));
        let e = Nostr.send(&c, &test_ctx()).await.unwrap_err();
        assert_eq!(e.to_string(), "Failed to connect to any relays.");
    }
}
