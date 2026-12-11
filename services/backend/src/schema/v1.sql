SET LOCAL search_path TO public;
CREATE TABLE store_format (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    version INTEGER NOT NULL,
    fingerprint BYTEA NOT NULL CHECK (length(fingerprint) = 32)
);
CREATE TABLE limits (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    account_bytes BIGINT NOT NULL,
    staging_bytes BIGINT NOT NULL CHECK (staging_bytes > 0 AND staging_bytes <= account_bytes),
    ciphertext_bytes BIGINT NOT NULL DEFAULT 0 CHECK (ciphertext_bytes >= 0)
);
CREATE TABLE accounts (
    id TEXT COLLATE "C" PRIMARY KEY
);
CREATE TABLE devices (
    account_id TEXT COLLATE "C" NOT NULL REFERENCES accounts(id),
    id TEXT COLLATE "C" NOT NULL,
    credential_digest BYTEA NOT NULL UNIQUE CHECK (length(credential_digest) = 32),
    PRIMARY KEY (account_id, id)
);
CREATE TABLE account_emails (
    email TEXT COLLATE "C" PRIMARY KEY,
    account_id TEXT COLLATE "C" NOT NULL UNIQUE REFERENCES accounts(id)
);
CREATE TABLE sessions (
    digest BYTEA PRIMARY KEY CHECK (length(digest) = 32),
    account_id TEXT COLLATE "C" NOT NULL,
    device_id TEXT COLLATE "C" NOT NULL,
    UNIQUE (account_id, device_id),
    FOREIGN KEY (account_id, device_id) REFERENCES devices(account_id, id)
);
CREATE TABLE email_requests (
    email TEXT COLLATE "C" NOT NULL,
    requested_at BIGINT NOT NULL
);
CREATE INDEX email_request_times ON email_requests(email, requested_at);
CREATE TABLE email_challenges (
    email TEXT COLLATE "C" PRIMARY KEY,
    id BYTEA NOT NULL CHECK (length(id) = 16),
    verifier BYTEA NOT NULL CHECK (length(verifier) = 32),
    expires_at BIGINT NOT NULL,
    attempts_left BIGINT NOT NULL CHECK (attempts_left > 0),
    delivered BOOLEAN NOT NULL
);
CREATE TABLE creation_tickets (
    email TEXT COLLATE "C" PRIMARY KEY,
    digest BYTEA NOT NULL UNIQUE CHECK (length(digest) = 32),
    device_digest BYTEA NOT NULL CHECK (length(device_digest) = 32),
    expires_at BIGINT NOT NULL
);
CREATE TABLE auth_clock (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    floor BIGINT NOT NULL CHECK (floor >= 0)
);
CREATE TABLE copies (
    id TEXT COLLATE "C" PRIMARY KEY,
    account_id TEXT COLLATE "C" NOT NULL,
    creator_id TEXT COLLATE "C" NOT NULL,
    creation_id BYTEA NOT NULL,
    recovery_record BYTEA NOT NULL,
    head TEXT COLLATE "C",
    UNIQUE (id, account_id),
    UNIQUE (account_id, creator_id, creation_id),
    FOREIGN KEY (account_id, creator_id) REFERENCES devices(account_id, id)
);
CREATE TABLE grants (
    copy_id TEXT COLLATE "C" NOT NULL,
    account_id TEXT COLLATE "C" NOT NULL,
    device_id TEXT COLLATE "C" NOT NULL,
    revoked BOOLEAN NOT NULL,
    PRIMARY KEY (copy_id, device_id),
    FOREIGN KEY (copy_id, account_id) REFERENCES copies(id, account_id),
    FOREIGN KEY (account_id, device_id) REFERENCES devices(account_id, id)
);
CREATE TABLE units (
    copy_id TEXT COLLATE "C" NOT NULL REFERENCES copies(id),
    id BYTEA NOT NULL,
    byte_length INTEGER NOT NULL CHECK (byte_length BETWEEN 1 AND 8388608),
    digest BYTEA NOT NULL CHECK (length(digest) = 32),
    ciphertext BYTEA NOT NULL CHECK (length(ciphertext) = byte_length),
    retained BOOLEAN NOT NULL,
    PRIMARY KEY (copy_id, id)
);
CREATE INDEX unit_usage ON units(copy_id, retained, byte_length);
CREATE TABLE publications (
    copy_id TEXT COLLATE "C" NOT NULL,
    device_id TEXT COLLATE "C" NOT NULL,
    operation_id BYTEA NOT NULL,
    request_digest BYTEA NOT NULL CHECK (length(request_digest) = 32),
    revision TEXT COLLATE "C",
    rejection TEXT COLLATE "C" CHECK (rejection IN ('stale_head', 'missing_material')),
    CHECK ((revision IS NULL) != (rejection IS NULL)),
    PRIMARY KEY (copy_id, device_id, operation_id),
    UNIQUE (copy_id, revision),
    FOREIGN KEY (copy_id, device_id) REFERENCES grants(copy_id, device_id)
);
ALTER TABLE copies ADD FOREIGN KEY (id, head) REFERENCES publications(copy_id, revision);
CREATE TABLE revision_units (
    copy_id TEXT COLLATE "C" NOT NULL,
    revision TEXT COLLATE "C" NOT NULL,
    ordinal INTEGER NOT NULL CHECK (ordinal >= 0),
    unit_id BYTEA NOT NULL,
    PRIMARY KEY (copy_id, revision, ordinal),
    FOREIGN KEY (copy_id, revision) REFERENCES publications(copy_id, revision),
    FOREIGN KEY (copy_id, unit_id) REFERENCES units(copy_id, id)
);
SET LOCAL search_path TO pg_catalog, public, pg_temp;
