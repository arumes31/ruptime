//! Notification provider `nostr`. Upstream: server/notification-providers/nostr.js
//! Upstream sends NIP-17 DMs gift-wrapped with NIP-59 (NIP-44 encryption, BIP-340 signatures, NIP-42 relay auth).
//! The Rust nostr crates depend on libsecp256k1 (C), which ADR-008 rules out, so sending is not implemented yet.
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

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
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB: needs a pure-Rust NIP-44/NIP-59 implementation (k256 schnorr + chacha20 + hkdf) and a relay client.
        anyhow::bail!("Nostr notifications are not supported in this build yet")
    }
}
