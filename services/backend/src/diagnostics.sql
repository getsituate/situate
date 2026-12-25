CREATE SCHEMA diagnostics;
CREATE TABLE diagnostics.reports (
    id UUID PRIMARY KEY,
    received_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    description TEXT NOT NULL CHECK (char_length(description) <= 4000),
    details JSONB NOT NULL CHECK (jsonb_typeof(details) = 'object')
);
CREATE INDEX reports_received_at ON diagnostics.reports (received_at);
