CREATE TABLE public.v1_recovery_challenges (
    copy_id TEXT COLLATE "C" REFERENCES v1_genesis(copy_id),
    device_id TEXT COLLATE "C" NOT NULL,
    id BYTEA CHECK (length(id) = 32),
    expires_at BIGINT NOT NULL CHECK (expires_at >= 300),
    challenge BYTEA NOT NULL CHECK (length(challenge) BETWEEN 1 AND 256),
    PRIMARY KEY (copy_id, id)
);

CREATE TABLE public.v1_recovery_admissions (
    copy_id TEXT COLLATE "C" REFERENCES v1_genesis(copy_id),
    counter BIGINT CHECK (counter BETWEEN 2 AND 64),
    device_id TEXT COLLATE "C" NOT NULL,
    challenge_id BYTEA NOT NULL CHECK (length(challenge_id) = 32),
    operation BYTEA NOT NULL CHECK (length(operation) = 32),
    entry_hash BYTEA NOT NULL CHECK (length(entry_hash) = 32),
    entry BYTEA NOT NULL CHECK (length(entry) BETWEEN 1 AND 1024),
    PRIMARY KEY (copy_id, counter),
    UNIQUE (copy_id, device_id),
    UNIQUE (copy_id, challenge_id)
);

CREATE TABLE public.v1_device_fences (
    copy_id TEXT COLLATE "C" REFERENCES v1_genesis(copy_id),
    device_id TEXT COLLATE "C",
    PRIMARY KEY (copy_id, device_id)
);
