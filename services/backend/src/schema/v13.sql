CREATE TABLE public.v1_deleted_copies (
    copy_id TEXT COLLATE "C" PRIMARY KEY REFERENCES v1_genesis(copy_id)
);

CREATE TABLE public.v1_deletion_verifications (
    copy_id TEXT COLLATE "C" REFERENCES v1_genesis(copy_id),
    device_id TEXT COLLATE "C",
    id BYTEA NOT NULL UNIQUE CHECK (octet_length(id) = 32),
    expires_at BIGINT NOT NULL CHECK (expires_at > 0),
    verifier BYTEA NOT NULL CHECK (octet_length(verifier) = 32),
    attempts_left SMALLINT NOT NULL CHECK (attempts_left BETWEEN 1 AND 5),
    delivered BOOLEAN NOT NULL DEFAULT FALSE,
    verified BOOLEAN NOT NULL DEFAULT FALSE,
    PRIMARY KEY (copy_id, device_id)
);
CREATE INDEX v1_deletion_verification_expiry ON public.v1_deletion_verifications(expires_at);
