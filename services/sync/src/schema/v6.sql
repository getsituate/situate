ALTER TABLE public.v1_staged_units ADD COLUMN retained BOOLEAN NOT NULL DEFAULT FALSE;
ALTER TABLE public.v1_staged_units ADD CONSTRAINT v1_retained_unit_has_bytes
    CHECK (NOT retained OR unit IS NOT NULL);
DROP INDEX public.v1_staged_unit_expiry;
CREATE INDEX v1_staged_unit_expiry ON public.v1_staged_units(expires_at, copy_id, id)
    WHERE NOT retained AND unit IS NOT NULL;
CREATE INDEX v1_staged_unit_tombstones ON public.v1_staged_units(copy_id, id)
    WHERE NOT retained AND unit IS NULL;
CREATE INDEX v1_reservation_expiry ON public.v1_reservations(expires_at, copy_id);

CREATE TABLE public.v1_first_publications (
    copy_id TEXT COLLATE "C" REFERENCES v1_genesis(copy_id),
    operation BYTEA CHECK (length(operation) = 32),
    input_digest BYTEA NOT NULL CHECK (length(input_digest) = 32),
    rejection SMALLINT CHECK (rejection IN (0, 2, 3, 4)),
    entry BYTEA CHECK (length(entry) BETWEEN 1 AND 8388608),
    CHECK ((rejection IS NULL) = (entry IS NOT NULL)),
    PRIMARY KEY (copy_id, operation)
);
CREATE UNIQUE INDEX v1_first_publication_per_copy ON public.v1_first_publications(copy_id)
    WHERE rejection IS NULL;
