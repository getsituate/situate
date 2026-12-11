ALTER TABLE public.v1_staged_units
    ADD COLUMN compactable BOOLEAN NOT NULL DEFAULT FALSE,
    ADD COLUMN retired_at BIGINT CHECK (retired_at > 0),
    DROP CONSTRAINT v1_retained_unit_has_bytes,
    ADD CONSTRAINT v1_retained_unit_has_bytes CHECK (NOT retained OR unit IS NOT NULL OR retired_at IS NOT NULL),
    ADD CONSTRAINT v1_retired_unit_is_payload CHECK (retired_at IS NULL OR (retained AND compactable));
CREATE INDEX v1_retired_payload ON public.v1_staged_units(copy_id, id)
    WHERE retired_at IS NOT NULL AND unit IS NOT NULL;

CREATE TABLE public.v1_download_leases (
    copy_id TEXT COLLATE "C" REFERENCES v1_reservations(copy_id) ON DELETE CASCADE,
    lease BYTEA CHECK (length(lease) = 32),
    device_id TEXT COLLATE "C" NOT NULL,
    revision BYTEA NOT NULL CHECK (length(revision) = 32),
    units BYTEA[] NOT NULL CHECK (cardinality(units) <= 256),
    expires_at BIGINT NOT NULL CHECK (expires_at > 0),
    PRIMARY KEY (copy_id, lease)
);
CREATE INDEX v1_download_lease_expiry ON public.v1_download_leases(expires_at, copy_id, lease);
