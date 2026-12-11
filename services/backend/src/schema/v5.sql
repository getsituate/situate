-- Distinct constraint names keep the layout identical while the v4 table still exists.
CREATE TABLE public.v1_genesis_rejections (
    copy_id TEXT COLLATE "C" CONSTRAINT v1_genesis_rejection_copy_present NOT NULL
        CONSTRAINT v1_genesis_rejection_copy REFERENCES v1_genesis(copy_id),
    operation BYTEA CONSTRAINT v1_genesis_rejection_operation_present NOT NULL
        CONSTRAINT v1_genesis_rejection_operation CHECK (length(operation) = 32),
    input_digest BYTEA NOT NULL CHECK (length(input_digest) = 32),
    CONSTRAINT v1_genesis_rejection_key PRIMARY KEY (copy_id, operation)
);

CREATE TABLE public.v1_staged_units (
    copy_id TEXT COLLATE "C" REFERENCES v1_genesis(copy_id),
    id BYTEA CHECK (length(id) = 32),
    byte_length INTEGER NOT NULL CHECK (byte_length BETWEEN 91 AND 8388608),
    digest BYTEA NOT NULL CHECK (length(digest) = 32),
    expires_at BIGINT NOT NULL CHECK (expires_at > 0),
    unit BYTEA CHECK (length(unit) = byte_length),
    PRIMARY KEY (copy_id, id)
);
CREATE INDEX v1_staged_unit_expiry ON public.v1_staged_units(expires_at, copy_id, id) WHERE unit IS NOT NULL;
