-- Microsoft Entra ID sign-in: the stable tenant/object binding of an account (no tokens are stored).
ALTER TABLE users ADD COLUMN entra_tid TEXT, ADD COLUMN entra_oid TEXT;
CREATE UNIQUE INDEX users_entra_binding ON users (entra_tid, entra_oid) WHERE entra_oid IS NOT NULL;
