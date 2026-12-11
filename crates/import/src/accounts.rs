//! Users, 2FA secrets and API keys of the upstream database (legacy and better-auth).
use super::*;

/// An upstream account on its way into `users`.
pub(super) struct NewUser {
    id: Option<i64>,
    username: String,
    hash: Option<String>,
    active: bool,
    timezone: Option<String>,
    twofa_secret: Option<String>,
    twofa_enabled: bool,
    twofa_last_token: Option<String>,
    /// Upstream ids that refer to this account: `l:<user.id>`, `b:<better_auth_user.id>`.
    aliases: Vec<String>,
}

/// Accounts from the legacy `user` table (bcrypt) and better-auth (scrypt in `better_auth_account`); ruptime-auth
/// verifies both and upgrades them to argon2 at login. A username in both: better-auth wins (it is newer).
/// API keys are imported after the accounts (see `api_keys`).
pub(super) async fn users(c: &mut Ctx<'_>, tx: &mut Tx<'_>) -> anyhow::Result<()> {
    let existing: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&mut **tx)
        .await?;
    if existing > 0 {
        let n = count(c, "better_auth_user")
            .await?
            .max(count(c, "user").await?);
        if n > 0 {
            c.report.warn(format!(
                "ruptime already has user accounts: {n} upstream account(s) and their API keys not imported"
            ));
        }
        return Ok(());
    }

    let mut list: Vec<NewUser> = vec![];
    if c.tables.contains("user") {
        for r in c.rows("user").await? {
            let (Some(id), Some(username)) = (i(&r, "id"), s(&r, "username")) else {
                continue;
            };
            let secret = s(&r, "twofa_secret").filter(|v| !v.is_empty());
            list.push(NewUser {
                id: Some(id),
                username,
                hash: s(&r, "password").filter(|v| !v.is_empty()),
                active: b(&r, "active").unwrap_or(true),
                timezone: s(&r, "timezone").filter(|v| !v.is_empty()),
                twofa_enabled: b(&r, "twofa_status").unwrap_or(false) && secret.is_some(),
                twofa_secret: secret,
                twofa_last_token: s(&r, "twofa_last_token").filter(|v| !v.is_empty()),
                aliases: vec![format!("l:{id}")],
            });
        }
    }
    if c.tables.contains("better_auth_user") {
        better_auth_users(c, &mut list).await?;
    }

    // Ids: legacy ids are kept; better-auth ids (strings) get a numeric one if they are not numeric already.
    let mut used: HashSet<i64> = list.iter().filter_map(|u| u.id).collect();
    for u in list.iter_mut().filter(|u| u.id.is_none()) {
        let id = u.aliases.iter().find_map(|a| {
            a.strip_prefix("b:")
                .and_then(|v| v.parse::<i64>().ok())
                .filter(|v| *v > 0 && !used.contains(v))
        });
        let id = id.unwrap_or_else(|| used.iter().max().copied().unwrap_or(0) + 1);
        used.insert(id);
        u.id = Some(id);
    }

    let mut map: BTreeMap<String, i64> = BTreeMap::new();
    let mut n = 0;
    for u in &list {
        let (Some(id), Some(hash)) = (u.id, &u.hash) else {
            c.report.warn(format!(
                "Upstream user `{}` has no password, not imported",
                u.username
            ));
            continue;
        };
        sqlx::query(
            "INSERT INTO users (id, username, password_hash, active, timezone, twofa_secret, twofa_enabled, twofa_last_token) \
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8)",
        )
        .bind(id)
        .bind(&u.username)
        .bind(hash)
        .bind(u.active)
        .bind(&u.timezone)
        .bind(&u.twofa_secret)
        .bind(u.twofa_enabled)
        .bind(&u.twofa_last_token)
        .execute(&mut **tx)
        .await?;
        for a in &u.aliases {
            map.insert(a.clone(), id);
        }
        n += 1;
    }
    c.report.add("users", n);
    api_keys(c, tx, &map).await
}

/// better-auth accounts merged into `list` (replacing a legacy account with the same username).
pub(super) async fn better_auth_users(
    c: &mut Ctx<'_>,
    list: &mut Vec<NewUser>,
) -> anyhow::Result<()> {
    let mut passwords = BTreeMap::new();
    if c.tables.contains("better_auth_account") {
        for r in c.rows("better_auth_account").await? {
            if s(&r, "providerId").as_deref() == Some("credential")
                && let (Some(user), Some(pw)) = (s(&r, "userId"), s(&r, "password"))
            {
                passwords.insert(user, pw);
            }
        }
    }
    // Renamed from better_auth_twoFactor by a later upstream migration.
    let mut secrets = BTreeMap::new();
    if let Some(table) = ["better_auth_twofactor", "better_auth_twoFactor"]
        .into_iter()
        .find(|t| c.tables.contains(*t))
    {
        for r in c.rows(table).await? {
            if let (Some(user), Some(secret)) = (s(&r, "userId"), s(&r, "secret")) {
                secrets.insert(user, secret);
            }
        }
    }
    let mut no_secret = 0;
    for r in c.rows("better_auth_user").await? {
        let Some(ba_id) = s(&r, "id") else { continue };
        let Some(username) = s(&r, "username")
            .filter(|v| !v.is_empty())
            .or_else(|| s(&r, "name"))
        else {
            continue;
        };
        let mut twofa_secret = None;
        let ba_twofa = b(&r, "twoFactorEnabled") == Some(true);
        if ba_twofa && !secrets.contains_key(&ba_id) {
            c.report.warn(format!(
                "User `{username}`: 2FA is on but its secret is missing, imported with 2FA disabled"
            ));
        }
        if ba_twofa && let Some(enc) = secrets.get(&ba_id) {
            match &c.auth_secret {
                None => no_secret += 1,
                Some(key) => match better_auth_decrypt(key, enc) {
                    Ok(plain) => twofa_secret = Some(base32(plain.as_bytes())),
                    Err(e) => c.report.warn(format!(
                        "User `{username}`: 2FA secret not decrypted ({e:#}), imported with 2FA disabled"
                    )),
                },
            }
        }
        let mut user = NewUser {
            id: None,
            username,
            hash: passwords.remove(&ba_id),
            active: b(&r, "banned") != Some(true),
            timezone: None,
            twofa_enabled: twofa_secret.is_some(),
            twofa_secret,
            twofa_last_token: None,
            aliases: vec![],
        };
        // Same username in the legacy table (not yet migrated by upstream at login): keep its id, timezone,
        // its bcrypt hash when better-auth has no password, and its 2FA when better-auth 2FA is off.
        if let Some(old) = list
            .iter()
            .position(|u| u.username == user.username)
            .map(|p| list.remove(p))
        {
            user.id = old.id;
            user.timezone = old.timezone;
            user.aliases = old.aliases;
            user.hash = user.hash.or(old.hash);
            if !ba_twofa {
                user.twofa_secret = old.twofa_secret;
                user.twofa_enabled = old.twofa_enabled;
                user.twofa_last_token = old.twofa_last_token;
            }
        }
        user.aliases.push(format!("b:{ba_id}"));
        list.push(user);
    }
    if no_secret > 0 {
        c.report.warn(format!(
            "{no_secret} user(s) imported with 2FA disabled: pass the upstream auth secret (--auth-secret, env UPTIME_KUMA_AUTH_SECRET or authSecret in db-config.json) to keep 2FA"
        ));
    }
    Ok(())
}

/// Prefix ruptime-auth gives better-auth key hashes (`ruptime_auth::BETTER_AUTH_KEY_PREFIX`; the test checks
/// they match, ruptime-auth is not a dependency of this crate).
pub(super) const BETTER_AUTH_KEY_PREFIX: &str = "ba-sha256:";

/// API keys, both verified by ruptime-auth:
/// - legacy `api_key` rows keep their id, so `uk<id>_<secret>` keys keep working (bcrypt). Upstream 3.x
///   recreated `api_key.user_id` empty; such keys go to the first imported user.
/// - `better_auth_apikey` stores base64url(sha256(key)) (default hasher, upstream does not disable it); those
///   rows get new ids after the legacy ones.
pub(super) async fn api_keys(
    c: &mut Ctx<'_>,
    tx: &mut Tx<'_>,
    users: &BTreeMap<String, i64>,
) -> anyhow::Result<()> {
    let mut n = 0;
    let mut lost = 0;
    if c.tables.contains("api_key") {
        let first = users.values().min().copied();
        for r in c.rows("api_key").await? {
            // Only an ownerless key (3.x emptied the column) goes to the first user; a key of an account that
            // was not imported must not authenticate as someone else.
            let owner = match s(&r, "user_id").filter(|u| !u.is_empty()) {
                None => first,
                Some(u) => users
                    .get(&format!("b:{u}"))
                    .or_else(|| users.get(&format!("l:{u}")))
                    .copied(),
            };
            let Some(id) = c.row_id("api_key", &r) else {
                continue;
            };
            let (Some(user), Some(hash)) = (owner, s(&r, "key")) else {
                lost += 1;
                continue;
            };
            sqlx::query(
                "INSERT INTO api_keys (id, user_id, name, key_hash, active, expires, created_date, scopes)                  VALUES ($1,$2,$3,$4,$5,$6,COALESCE($7, now()),'{rest_read,mcp_read,mcp_write}')",
            )
            .bind(id)
            .bind(user)
            .bind(s(&r, "name").unwrap_or_default())
            .bind(hash)
            .bind(b(&r, "active").unwrap_or(true))
            .bind(t(&r, "expires"))
            .bind(t(&r, "created_date"))
            .execute(&mut **tx)
            .await?;
            n += 1;
        }
    }
    if c.tables.contains("better_auth_apikey") {
        // New ids continue after the legacy ones just inserted.
        sqlx::query(
            "SELECT setval(pg_get_serial_sequence('api_keys', 'id'), COALESCE(MAX(id), 1), MAX(id) IS NOT NULL) FROM api_keys",
        )
        .execute(&mut **tx)
        .await?;
        for r in c.rows("better_auth_apikey").await? {
            // `referenceId` since better-auth 1.6, `userId` before.
            let owner = s(&r, "referenceId")
                .or_else(|| s(&r, "userId"))
                .and_then(|u| users.get(&format!("b:{u}")).copied());
            let (Some(user), Some(key)) = (owner, s(&r, "key").filter(|k| !k.is_empty())) else {
                lost += 1;
                continue;
            };
            sqlx::query(
                "INSERT INTO api_keys (user_id, name, key_hash, active, expires, created_date, scopes)                  VALUES ($1,$2,$3,$4,$5,COALESCE($6, now()),'{rest_read,mcp_read,mcp_write}')",
            )
            .bind(user)
            .bind(s(&r, "name").unwrap_or_default())
            .bind(format!("{BETTER_AUTH_KEY_PREFIX}{key}"))
            .bind(b(&r, "enabled").unwrap_or(true))
            .bind(t(&r, "expiresAt"))
            .bind(t(&r, "createdAt"))
            .execute(&mut **tx)
            .await?;
            n += 1;
        }
    }
    if lost > 0 {
        c.report.warn(format!(
            "{lost} upstream API key(s) not imported (their user account was not imported)"
        ));
    }
    c.report.add("api_keys", n);
    Ok(())
}

/// better-auth `symmetricDecrypt` (better-auth 1.7 src/crypto): hex of 24-byte nonce + XChaCha20-Poly1305
/// ciphertext, key = SHA-256 of the secret, optionally wrapped in a `$ba$<version>$` envelope.
pub(super) fn better_auth_decrypt(secret: &str, data: &str) -> anyhow::Result<String> {
    use chacha20poly1305::aead::{Aead, KeyInit};
    use chacha20poly1305::{XChaCha20Poly1305, XNonce};
    use sha2::Digest;

    let hex = match data.strip_prefix("$ba$") {
        Some(rest) => {
            rest.split_once('$')
                .ok_or_else(|| anyhow::anyhow!("malformed envelope"))?
                .1
        }
        None => data,
    };
    let bytes = from_hex(hex.trim()).ok_or_else(|| anyhow::anyhow!("not hex"))?;
    if bytes.len() < 24 + 16 {
        bail!("too short");
    }
    let key = sha2::Sha256::digest(secret.as_bytes());
    let cipher =
        XChaCha20Poly1305::new_from_slice(&key).map_err(|_| anyhow::anyhow!("bad key length"))?;
    let (nonce, ciphertext) = bytes.split_at(24);
    let nonce = XNonce::try_from(nonce).map_err(|_| anyhow::anyhow!("bad nonce"))?;
    let plain = cipher
        .decrypt(&nonce, ciphertext)
        .map_err(|_| anyhow::anyhow!("wrong auth secret"))?;
    Ok(String::from_utf8(plain)?)
}

pub(super) fn from_hex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

/// RFC 4648 base32 without padding: better-auth uses the secret's UTF-8 bytes as the TOTP key (its otpauth
/// URI base32-encodes them), ruptime stores the base32 form.
pub(super) fn base32(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut out = String::with_capacity(bytes.len() * 8 / 5 + 1);
    let (mut buf, mut bits) = (0u32, 0u32);
    for &byte in bytes {
        buf = (buf << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(char::from(ALPHABET[((buf >> bits) & 31) as usize]));
        }
        buf &= (1 << bits) - 1;
    }
    if bits > 0 {
        out.push(char::from(ALPHABET[((buf << (5 - bits)) & 31) as usize]));
    }
    out
}
