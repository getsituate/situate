ALTER TABLE public.v1_genesis ALTER COLUMN attachment DROP NOT NULL;

CREATE TABLE public.v1_restart_reservation_rejections (
    old_copy_id TEXT COLLATE "C" REFERENCES v1_reservations(copy_id),
    caller_id TEXT COLLATE "C",
    operation BYTEA CHECK (length(operation) = 32),
    input_digest BYTEA NOT NULL CHECK (length(input_digest) = 32),
    PRIMARY KEY (old_copy_id, caller_id, operation)
);

CREATE TABLE public.v1_restart_cutovers (
    successor_id TEXT COLLATE "C" PRIMARY KEY REFERENCES v1_restarts(successor_id),
    old_copy_id TEXT COLLATE "C" NOT NULL REFERENCES v1_reservations(copy_id),
    input_digest BYTEA NOT NULL CHECK (length(input_digest) = 32),
    rejection SMALLINT CHECK (rejection BETWEEN 0 AND 4),
    entry_hash BYTEA CHECK (length(entry_hash) = 32),
    old_record BYTEA CHECK (length(old_record) BETWEEN 1 AND 512),
    CHECK ((rejection IS NULL) = (entry_hash IS NOT NULL)),
    CHECK ((rejection IS NULL) = (old_record IS NOT NULL))
);
CREATE UNIQUE INDEX v1_restart_superseded_copy ON public.v1_restart_cutovers(old_copy_id) WHERE rejection IS NULL;

CREATE TABLE public.v1_restart_supersession_members (
    successor_id TEXT COLLATE "C" REFERENCES v1_restart_cutovers(successor_id),
    device_id TEXT COLLATE "C",
    PRIMARY KEY (successor_id, device_id)
);
