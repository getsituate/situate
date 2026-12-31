CREATE SCHEMA support;
CREATE TABLE support.report_tokens (
    id UUID PRIMARY KEY,
    owner_digest BYTEA NOT NULL CHECK (octet_length(owner_digest) = 32),
    token_digest BYTEA NOT NULL UNIQUE CHECK (octet_length(token_digest) = 32),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at TIMESTAMPTZ NOT NULL DEFAULT now() + interval '720 hours'
);
