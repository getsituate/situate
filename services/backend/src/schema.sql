CREATE SCHEMA account;
CREATE SCHEMA sync;

CREATE TABLE public.store_format (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    version INTEGER NOT NULL,
    fingerprint BYTEA NOT NULL CHECK (length(fingerprint) = 32)
);

CREATE TABLE public.service_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    namespace BYTEA NOT NULL CHECK (length(namespace) = 32),
    clock_floor BIGINT NOT NULL DEFAULT 0 CHECK (clock_floor >= 0),
    auth_floor BIGINT NOT NULL DEFAULT 0 CHECK (auth_floor >= 0),
    account_bytes BIGINT NOT NULL,
    staging_bytes BIGINT NOT NULL CHECK (staging_bytes > 0 AND staging_bytes <= account_bytes),
    ciphertext_bytes BIGINT NOT NULL DEFAULT 0 CHECK (ciphertext_bytes >= 0)
);

CREATE TABLE public.retired_identifiers (
    kind TEXT NOT NULL CHECK (kind IN ('account', 'workspace')),
    id TEXT COLLATE "C" NOT NULL,
    PRIMARY KEY (kind, id)
);

CREATE TABLE account.accounts (
    id TEXT COLLATE "C" PRIMARY KEY,
    email TEXT COLLATE "C" NOT NULL UNIQUE
);

CREATE TABLE account.devices (
    account_id TEXT COLLATE "C" NOT NULL REFERENCES account.accounts(id),
    id TEXT COLLATE "C" NOT NULL,
    credential_digest BYTEA NOT NULL UNIQUE CHECK (length(credential_digest) = 32),
    hostname TEXT CHECK (octet_length(hostname) BETWEEN 1 AND 255),
    PRIMARY KEY (account_id, id)
);

CREATE TABLE account.sessions (
    session_id TEXT COLLATE "C" NOT NULL UNIQUE CHECK (session_id ~ '^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$'),
    digest BYTEA PRIMARY KEY CHECK (length(digest) = 32),
    account_id TEXT COLLATE "C" NOT NULL,
    device_id TEXT COLLATE "C" NOT NULL,
    UNIQUE (account_id, device_id),
    FOREIGN KEY (account_id, device_id) REFERENCES account.devices(account_id, id)
);

CREATE TABLE account.email_requests (
    email TEXT COLLATE "C" NOT NULL,
    requested_at BIGINT NOT NULL
);
CREATE INDEX email_request_times ON account.email_requests(email, requested_at);

CREATE TABLE account.email_challenges (
    email TEXT COLLATE "C" PRIMARY KEY,
    id BYTEA NOT NULL CHECK (length(id) = 16),
    verifier BYTEA NOT NULL CHECK (length(verifier) = 32),
    expires_at BIGINT NOT NULL,
    attempts_left BIGINT NOT NULL CHECK (attempts_left > 0),
    delivered BOOLEAN NOT NULL
);

CREATE TABLE account.creation_tickets (
    email TEXT COLLATE "C" PRIMARY KEY,
    digest BYTEA NOT NULL UNIQUE CHECK (length(digest) = 32),
    device_digest BYTEA NOT NULL CHECK (length(device_digest) = 32),
    expires_at BIGINT NOT NULL
);

CREATE TABLE account.account_deletion_challenges (
    account_id TEXT COLLATE "C" NOT NULL,
    device_id TEXT COLLATE "C" NOT NULL,
    session_digest BYTEA NOT NULL CHECK (octet_length(session_digest) = 32),
    id BYTEA NOT NULL UNIQUE CHECK (octet_length(id) = 32),
    expires_at BIGINT NOT NULL CHECK (expires_at > 0),
    verifier BYTEA CHECK (octet_length(verifier) = 32),
    attempts_left SMALLINT NOT NULL CHECK (attempts_left BETWEEN 0 AND 5),
    delivered BOOLEAN NOT NULL DEFAULT FALSE,
    PRIMARY KEY (account_id, device_id),
    FOREIGN KEY (account_id, device_id) REFERENCES account.devices(account_id, id),
    CHECK ((verifier IS NULL) = (attempts_left = 0)),
    CHECK (verifier IS NOT NULL OR delivered)
);
CREATE INDEX account_deletion_challenge_expiry ON account.account_deletion_challenges(expires_at);

CREATE TABLE sync.workspaces (
    copy_id TEXT COLLATE "C" PRIMARY KEY,
    account_id TEXT COLLATE "C" NOT NULL,
    creator_id TEXT COLLATE "C" NOT NULL,
    creation_id BYTEA NOT NULL CHECK (length(creation_id) = 32),
    reservation_expires_at BIGINT NOT NULL CHECK (reservation_expires_at >= 86400),
    workspace_name TEXT CHECK (octet_length(workspace_name) BETWEEN 1 AND 1024),
    recovery_attachment BYTEA CHECK (length(recovery_attachment) BETWEEN 1 AND 512),
    deleted BOOLEAN NOT NULL DEFAULT FALSE,
    CHECK (NOT deleted OR (workspace_name IS NULL AND recovery_attachment IS NULL)),
    UNIQUE (account_id, creator_id, creation_id),
    FOREIGN KEY (account_id, creator_id) REFERENCES account.devices(account_id, id)
);
CREATE INDEX reservation_expiry ON sync.workspaces(reservation_expires_at, copy_id);

CREATE TABLE sync.workspace_log (
    copy_id TEXT COLLATE "C" REFERENCES sync.workspaces(copy_id),
    counter BIGINT CHECK (counter >= 0),
    kind TEXT NOT NULL,
    device_id TEXT COLLATE "C" NOT NULL,
    operation BYTEA NOT NULL CHECK (length(operation) = 32),
    entry_hash BYTEA NOT NULL CHECK (length(entry_hash) = 32),
    entry BYTEA NOT NULL,
    record BYTEA CHECK (length(record) BETWEEN 106 AND 122),
    challenge_id BYTEA CHECK (length(challenge_id) = 32),
    attempt_id BYTEA,
    -- References to this key require an installed genesis, not just a reservation.
    genesis_id TEXT COLLATE "C" GENERATED ALWAYS AS (CASE WHEN counter = 0 THEN copy_id END) STORED UNIQUE,
    previous_counter BIGINT GENERATED ALWAYS AS (nullif(counter, 0) - 1) STORED,
    PRIMARY KEY (copy_id, counter),
    FOREIGN KEY (copy_id, previous_counter) REFERENCES sync.workspace_log(copy_id, counter),
    UNIQUE (copy_id, device_id, kind, operation),
    CHECK (CASE
        WHEN kind = 'genesis' THEN counter = 0 AND length(entry) BETWEEN 1 AND 512
        WHEN kind = 'publish' THEN counter >= 1 AND length(entry) BETWEEN 1 AND 8388608
        WHEN kind IN ('pair', 'recover', 'replace') THEN counter >= 2 AND length(entry) BETWEEN 1 AND 1024
        ELSE FALSE END),
    CHECK ((kind IN ('genesis', 'replace')) = (record IS NOT NULL)),
    CHECK ((kind = 'recover') = (challenge_id IS NOT NULL)),
    CHECK ((kind = 'pair') = (attempt_id IS NOT NULL))
);
CREATE INDEX log_predecessor ON sync.workspace_log(copy_id, previous_counter);
CREATE UNIQUE INDEX admitted_device ON sync.workspace_log(copy_id, device_id)
    WHERE kind IN ('pair', 'recover');
CREATE UNIQUE INDEX used_challenge ON sync.workspace_log(copy_id, challenge_id) WHERE challenge_id IS NOT NULL;
CREATE UNIQUE INDEX used_attempt ON sync.workspace_log(copy_id, attempt_id) WHERE attempt_id IS NOT NULL;

-- Signed successes are their own receipts. Only non-log outcomes belong here.
CREATE TABLE sync.operation_receipts (
    copy_id TEXT COLLATE "C" REFERENCES sync.workspace_log(genesis_id),
    device_id TEXT COLLATE "C",
    action TEXT,
    operation BYTEA CHECK (length(operation) = 32),
    input_digest BYTEA NOT NULL CHECK (length(input_digest) = 32),
    rejection SMALLINT,
    recorded_at BIGINT NOT NULL CHECK (recorded_at >= 0),
    PRIMARY KEY (copy_id, device_id, action, operation),
    CHECK (CASE
        WHEN action IN ('genesis', 'replace', 'restart') THEN rejection IS NOT DISTINCT FROM 0
        WHEN action IN ('first_publish', 'publish') THEN rejection IS NOT NULL AND rejection IN (0, 2, 3, 4)
        WHEN action = 'pair' THEN rejection IS NOT NULL AND rejection IN (0, 1)
        WHEN action = 'cancel_pairing' THEN rejection IS NULL OR rejection IN (0, 1)
        WHEN action = 'delete' THEN rejection IS NULL OR rejection IN (0, 1, 4)
        ELSE FALSE END)
);
CREATE INDEX recent_rejections ON sync.operation_receipts(copy_id, action, recorded_at, device_id)
    WHERE rejection IS NOT NULL;
CREATE UNIQUE INDEX creator_rejection ON sync.operation_receipts(copy_id, action, operation)
    WHERE action IN ('genesis', 'first_publish');
CREATE UNIQUE INDEX publication_rejection ON sync.operation_receipts(copy_id, device_id, operation)
    WHERE action IN ('first_publish', 'publish');

CREATE TABLE sync.encrypted_objects (
    copy_id TEXT COLLATE "C" REFERENCES sync.workspace_log(genesis_id),
    id BYTEA CHECK (length(id) = 32),
    byte_length INTEGER NOT NULL CHECK (byte_length BETWEEN 91 AND 8388608),
    digest BYTEA NOT NULL CHECK (length(digest) = 32),
    expires_at BIGINT NOT NULL CHECK (expires_at > 0),
    unit BYTEA CHECK (length(unit) = byte_length),
    uploader_id TEXT COLLATE "C" NOT NULL,
    retained BOOLEAN NOT NULL DEFAULT FALSE,
    compactable BOOLEAN NOT NULL DEFAULT FALSE,
    retired_at BIGINT CHECK (retired_at > 0),
    PRIMARY KEY (copy_id, id),
    CHECK (NOT retained OR unit IS NOT NULL OR retired_at IS NOT NULL),
    CHECK (retired_at IS NULL OR (retained AND compactable))
);

CREATE INDEX retired_payload ON sync.encrypted_objects(copy_id, id)
    WHERE retired_at IS NOT NULL AND unit IS NOT NULL;

CREATE INDEX staged_unit_expiry ON sync.encrypted_objects(expires_at, copy_id, id)
    WHERE NOT retained AND unit IS NOT NULL;
CREATE INDEX staged_bindings ON sync.encrypted_objects(copy_id, id)
    WHERE NOT retained;
CREATE INDEX current_payload ON sync.encrypted_objects(copy_id, id)
    WHERE retained AND compactable AND retired_at IS NULL;

CREATE TABLE sync.download_leases (
    copy_id TEXT COLLATE "C" REFERENCES sync.workspaces(copy_id) ON DELETE CASCADE,
    lease BYTEA CHECK (length(lease) = 32),
    device_id TEXT COLLATE "C" NOT NULL,
    revision BYTEA NOT NULL CHECK (length(revision) = 32),
    units BYTEA[] NOT NULL CHECK (cardinality(units) <= 256),
    expires_at BIGINT NOT NULL CHECK (expires_at > 0),
    PRIMARY KEY (copy_id, lease)
);
CREATE INDEX download_lease_expiry ON sync.download_leases(expires_at, copy_id, lease);

CREATE TABLE sync.recovery_challenges (
    copy_id TEXT COLLATE "C" REFERENCES sync.workspace_log(genesis_id),
    device_id TEXT COLLATE "C" NOT NULL,
    id BYTEA CHECK (length(id) = 32),
    expires_at BIGINT NOT NULL CHECK (expires_at >= 300),
    challenge BYTEA NOT NULL CHECK (length(challenge) BETWEEN 1 AND 256),
    PRIMARY KEY (copy_id, id)
);

CREATE TABLE sync.pairing_attempts (
    copy_id TEXT COLLATE "C" REFERENCES sync.workspace_log(genesis_id),
    id BYTEA CHECK (octet_length(id) = 32),
    requester TEXT COLLATE "C" NOT NULL,
    approver TEXT COLLATE "C" NOT NULL CHECK (approver <> requester),
    pin BYTEA NOT NULL CHECK (octet_length(pin) = 32),
    expires_at BIGINT NOT NULL CHECK (expires_at >= 600),
    context BYTEA CHECK (octet_length(context) BETWEEN 1 AND 320),
    PRIMARY KEY (copy_id, id)
);
CREATE UNIQUE INDEX pairing_requester_pending ON sync.pairing_attempts(copy_id, requester)
    WHERE context IS NOT NULL;
CREATE INDEX pairing_expiry ON sync.pairing_attempts(expires_at, copy_id, id)
    WHERE context IS NOT NULL;

CREATE TABLE sync.pairing_messages (
    copy_id TEXT COLLATE "C",
    attempt_id BYTEA,
    phase SMALLINT CHECK (phase BETWEEN 0 AND 5),
    message BYTEA NOT NULL CHECK (octet_length(message) BETWEEN 1 AND 1024),
    PRIMARY KEY (copy_id, attempt_id, phase),
    FOREIGN KEY (copy_id, attempt_id) REFERENCES sync.pairing_attempts(copy_id, id)
);
ALTER TABLE sync.workspace_log ADD FOREIGN KEY (copy_id, attempt_id) REFERENCES sync.pairing_attempts(copy_id, id);

CREATE TABLE sync.restarts (
    successor_id TEXT COLLATE "C" PRIMARY KEY REFERENCES sync.workspaces(copy_id),
    old_copy_id TEXT COLLATE "C" NOT NULL REFERENCES sync.workspace_log(genesis_id),
    account_id TEXT COLLATE "C" NOT NULL REFERENCES account.accounts(id),
    caller_id TEXT COLLATE "C" NOT NULL,
    reservation_operation BYTEA NOT NULL CHECK (length(reservation_operation) = 32),
    old_tip BYTEA NOT NULL CHECK (length(old_tip) = 32),
    cutover BYTEA NOT NULL CHECK (length(cutover) = 32),
    allowance BIGINT NOT NULL CHECK (allowance BETWEEN 0 AND 1000000000),
    cancelled BOOLEAN NOT NULL DEFAULT FALSE,
    input_digest BYTEA CHECK (length(input_digest) = 32),
    rejection SMALLINT CHECK (rejection BETWEEN 0 AND 4),
    entry_hash BYTEA CHECK (length(entry_hash) = 32),
    committed_successor TEXT COLLATE "C" GENERATED ALWAYS AS
        (CASE WHEN entry_hash IS NOT NULL THEN successor_id END) STORED UNIQUE,
    CHECK ((input_digest IS NOT NULL) = (entry_hash IS NOT NULL OR rejection IS NOT NULL)),
    CHECK (entry_hash IS NULL OR NOT cancelled),
    CHECK (rejection IS NULL OR cancelled),
    UNIQUE (account_id, cutover),
    UNIQUE (old_copy_id, caller_id, reservation_operation),
    FOREIGN KEY (account_id, caller_id) REFERENCES account.devices(account_id, id),
    CHECK (successor_id <> old_copy_id)
);
CREATE UNIQUE INDEX restart_superseded_copy ON sync.restarts(old_copy_id) WHERE entry_hash IS NOT NULL;

CREATE TABLE sync.restart_verifications (
    successor_id TEXT COLLATE "C" PRIMARY KEY REFERENCES sync.restarts(successor_id),
    first_entry_hash BYTEA NOT NULL CHECK (length(first_entry_hash) = 32),
    id BYTEA NOT NULL UNIQUE CHECK (length(id) = 32),
    expires_at BIGINT NOT NULL CHECK (expires_at > 0),
    verifier BYTEA CHECK (length(verifier) = 32),
    attempts_left BIGINT NOT NULL CHECK (attempts_left BETWEEN 0 AND 5),
    delivered BOOLEAN NOT NULL DEFAULT FALSE,
    verified BOOLEAN NOT NULL DEFAULT FALSE,
    CHECK ((verifier IS NULL) = (attempts_left = 0))
);

CREATE TABLE sync.restart_members (
    successor_id TEXT COLLATE "C" REFERENCES sync.restarts(committed_successor),
    device_id TEXT COLLATE "C",
    PRIMARY KEY (successor_id, device_id)
);

CREATE TABLE sync.deletion_verifications (
    copy_id TEXT COLLATE "C" REFERENCES sync.workspace_log(genesis_id),
    device_id TEXT COLLATE "C",
    id BYTEA NOT NULL UNIQUE CHECK (octet_length(id) = 32),
    expires_at BIGINT NOT NULL CHECK (expires_at > 0),
    verifier BYTEA NOT NULL CHECK (octet_length(verifier) = 32),
    attempts_left SMALLINT NOT NULL CHECK (attempts_left BETWEEN 1 AND 5),
    delivered BOOLEAN NOT NULL DEFAULT FALSE,
    verified BOOLEAN NOT NULL DEFAULT FALSE,
    PRIMARY KEY (copy_id, device_id)
);
CREATE INDEX deletion_verification_expiry ON sync.deletion_verifications(expires_at);
