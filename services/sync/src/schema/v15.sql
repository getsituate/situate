CREATE TABLE public.deleted_accounts (
    id TEXT COLLATE "C" PRIMARY KEY
);

CREATE TABLE public.account_deleted_copies (
    id TEXT COLLATE "C" PRIMARY KEY
);

CREATE TABLE public.account_deletion_challenges (
    account_id TEXT COLLATE "C" NOT NULL,
    device_id TEXT COLLATE "C" NOT NULL,
    session_digest BYTEA NOT NULL CHECK (octet_length(session_digest) = 32),
    id BYTEA NOT NULL UNIQUE CHECK (octet_length(id) = 32),
    expires_at BIGINT NOT NULL CHECK (expires_at > 0),
    verifier BYTEA CHECK (octet_length(verifier) = 32),
    attempts_left SMALLINT NOT NULL CHECK (attempts_left BETWEEN 0 AND 5),
    delivered BOOLEAN NOT NULL DEFAULT FALSE,
    PRIMARY KEY (account_id, device_id),
    FOREIGN KEY (account_id, device_id) REFERENCES public.devices(account_id, id),
    CHECK ((verifier IS NULL) = (attempts_left = 0)),
    CHECK (verifier IS NOT NULL OR delivered)
);
CREATE INDEX account_deletion_challenge_expiry ON public.account_deletion_challenges(expires_at);
