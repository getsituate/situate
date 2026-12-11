CREATE TABLE public.v1_genesis (
    copy_id TEXT COLLATE "C" PRIMARY KEY REFERENCES v1_reservations(copy_id),
    operation BYTEA NOT NULL CHECK (length(operation) = 32),
    entry_hash BYTEA NOT NULL CHECK (length(entry_hash) = 32),
    entry BYTEA NOT NULL CHECK (length(entry) BETWEEN 1 AND 512),
    attachment BYTEA NOT NULL CHECK (length(attachment) BETWEEN 1 AND 512)
);
CREATE TABLE public.v1_genesis_rejections (
    copy_id TEXT COLLATE "C" REFERENCES v1_genesis(copy_id),
    operation BYTEA CHECK (length(operation) = 32),
    entry_hash BYTEA NOT NULL CHECK (length(entry_hash) = 32),
    entry BYTEA NOT NULL CHECK (length(entry) BETWEEN 1 AND 512),
    attachment BYTEA NOT NULL CHECK (length(attachment) BETWEEN 1 AND 512),
    PRIMARY KEY (copy_id, operation)
);
