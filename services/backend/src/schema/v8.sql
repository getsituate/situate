ALTER TABLE public.v1_recovery_admissions DROP CONSTRAINT v1_recovery_admissions_counter_check;
ALTER TABLE public.v1_recovery_admissions ADD CONSTRAINT v1_recovery_admissions_counter_check
    CHECK (counter BETWEEN 2 AND 8255);

ALTER TABLE public.v1_staged_units ADD COLUMN uploader_id TEXT COLLATE "C";

CREATE TABLE public.v1_following_publications (
    copy_id TEXT COLLATE "C" REFERENCES v1_genesis(copy_id),
    device_id TEXT COLLATE "C",
    operation BYTEA CHECK (length(operation) = 32),
    input_digest BYTEA NOT NULL CHECK (length(input_digest) = 32),
    counter BIGINT CHECK (counter BETWEEN 2 AND 8255),
    rejection SMALLINT CHECK (rejection IN (0, 2, 3, 4)),
    entry BYTEA CHECK (length(entry) BETWEEN 1 AND 8388608),
    CHECK ((rejection IS NULL) = (entry IS NOT NULL)),
    CHECK ((counter IS NULL) = (entry IS NULL)),
    PRIMARY KEY (copy_id, device_id, operation),
    UNIQUE (copy_id, counter)
);
