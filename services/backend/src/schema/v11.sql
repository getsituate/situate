CREATE TABLE public.v1_pairing_attempts (
    copy_id TEXT COLLATE "C" REFERENCES v1_genesis(copy_id),
    id BYTEA CHECK (octet_length(id) = 32),
    requester TEXT COLLATE "C" NOT NULL,
    approver TEXT COLLATE "C" NOT NULL CHECK (approver <> requester),
    pin BYTEA NOT NULL CHECK (octet_length(pin) = 32),
    expires_at BIGINT NOT NULL CHECK (expires_at >= 600),
    context BYTEA CHECK (octet_length(context) BETWEEN 1 AND 320),
    PRIMARY KEY (copy_id, id)
);
CREATE UNIQUE INDEX v1_pairing_requester_pending ON public.v1_pairing_attempts(copy_id, requester)
    WHERE context IS NOT NULL;
CREATE INDEX v1_pairing_expiry ON public.v1_pairing_attempts(expires_at, copy_id, id)
    WHERE context IS NOT NULL;

CREATE TABLE public.v1_pairing_phases (
    copy_id TEXT COLLATE "C",
    attempt_id BYTEA,
    phase SMALLINT CHECK (phase BETWEEN 0 AND 5),
    message BYTEA NOT NULL CHECK (octet_length(message) BETWEEN 1 AND 1024),
    PRIMARY KEY (copy_id, attempt_id, phase),
    FOREIGN KEY (copy_id, attempt_id) REFERENCES v1_pairing_attempts(copy_id, id)
);

CREATE TABLE public.v1_pairing_admissions (
    copy_id TEXT COLLATE "C",
    counter BIGINT CHECK (counter BETWEEN 2 AND 8255),
    device_id TEXT COLLATE "C" NOT NULL,
    attempt_id BYTEA NOT NULL,
    operation BYTEA NOT NULL CHECK (octet_length(operation) = 32),
    entry_hash BYTEA NOT NULL CHECK (octet_length(entry_hash) = 32),
    entry BYTEA NOT NULL CHECK (octet_length(entry) BETWEEN 1 AND 1024),
    PRIMARY KEY (copy_id, counter),
    UNIQUE (copy_id, device_id),
    UNIQUE (copy_id, attempt_id),
    FOREIGN KEY (copy_id, attempt_id) REFERENCES v1_pairing_attempts(copy_id, id)
);

CREATE TABLE public.v1_pairing_receipts (
    copy_id TEXT COLLATE "C" REFERENCES v1_genesis(copy_id),
    device_id TEXT COLLATE "C",
    action SMALLINT CHECK (action IN (1, 34)),
    operation BYTEA CHECK (octet_length(operation) = 32),
    input_digest BYTEA NOT NULL CHECK (octet_length(input_digest) = 32),
    rejection SMALLINT CHECK (rejection BETWEEN 0 AND 4),
    CHECK (action = 34 OR rejection IS NOT NULL),
    PRIMARY KEY (copy_id, device_id, action, operation)
);
