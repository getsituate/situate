CREATE TABLE public.v1_restarts (
    successor_id TEXT COLLATE "C" PRIMARY KEY REFERENCES v1_reservations(copy_id),
    old_copy_id TEXT COLLATE "C" NOT NULL REFERENCES v1_genesis(copy_id),
    account_id TEXT COLLATE "C" NOT NULL REFERENCES accounts(id),
    caller_id TEXT COLLATE "C" NOT NULL,
    reservation_operation BYTEA NOT NULL CHECK (length(reservation_operation) = 32),
    old_tip BYTEA NOT NULL CHECK (length(old_tip) = 32),
    cutover BYTEA NOT NULL CHECK (length(cutover) = 32),
    allowance BIGINT NOT NULL CHECK (allowance BETWEEN 0 AND 1000000000),
    cancelled BOOLEAN NOT NULL DEFAULT FALSE,
    UNIQUE (account_id, cutover),
    UNIQUE (old_copy_id, caller_id, reservation_operation),
    FOREIGN KEY (account_id, caller_id) REFERENCES devices(account_id, id),
    CHECK (successor_id <> old_copy_id)
);

CREATE TABLE public.v1_restart_verifications (
    successor_id TEXT COLLATE "C" PRIMARY KEY REFERENCES v1_restarts(successor_id),
    first_entry_hash BYTEA NOT NULL CHECK (length(first_entry_hash) = 32),
    id BYTEA NOT NULL UNIQUE CHECK (length(id) = 32),
    expires_at BIGINT NOT NULL CHECK (expires_at > 0),
    verifier BYTEA CHECK (length(verifier) = 32),
    attempts_left BIGINT NOT NULL CHECK (attempts_left BETWEEN 0 AND 5),
    delivered BOOLEAN NOT NULL DEFAULT FALSE,
    verified BOOLEAN NOT NULL DEFAULT FALSE,
    CHECK ((verifier IS NULL) = (attempts_left = 0))
);
