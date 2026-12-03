CREATE TABLE public.v1_management_receipts (
    copy_id TEXT COLLATE "C" REFERENCES v1_genesis(copy_id),
    device_id TEXT COLLATE "C",
    action SMALLINT CHECK (action IN (33, 35)),
    operation BYTEA CHECK (octet_length(operation) = 32),
    input_digest BYTEA NOT NULL CHECK (octet_length(input_digest) = 32),
    rejection SMALLINT CHECK (rejection IN (0, 1, 4)),
    PRIMARY KEY (copy_id, device_id, action, operation)
);
