CREATE TABLE public.v1_genesis_recovery_records (
    copy_id TEXT COLLATE "C" PRIMARY KEY REFERENCES public.v1_genesis(copy_id),
    record BYTEA NOT NULL CHECK (octet_length(record) BETWEEN 106 AND 122)
);

CREATE TABLE public.v1_recovery_replacements (
    copy_id TEXT COLLATE "C" NOT NULL REFERENCES public.v1_genesis(copy_id),
    device_id TEXT COLLATE "C" NOT NULL,
    operation BYTEA NOT NULL CHECK (octet_length(operation) = 32),
    input_digest BYTEA NOT NULL CHECK (octet_length(input_digest) = 32),
    counter BIGINT CHECK (counter BETWEEN 2 AND 8255),
    entry BYTEA CHECK (octet_length(entry) BETWEEN 1 AND 1024),
    record BYTEA CHECK (octet_length(record) BETWEEN 106 AND 122),
    PRIMARY KEY (copy_id, device_id, operation),
    UNIQUE (copy_id, counter),
    CHECK ((counter IS NULL) = (entry IS NULL) AND (entry IS NULL) = (record IS NULL))
);
