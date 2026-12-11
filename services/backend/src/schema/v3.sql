CREATE TABLE public.v1_deployment (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    namespace BYTEA NOT NULL CHECK (length(namespace) = 32),
    clock_floor BIGINT NOT NULL CHECK (clock_floor >= 0)
);
CREATE TABLE public.v1_reservations (
    copy_id TEXT COLLATE "C" PRIMARY KEY,
    account_id TEXT COLLATE "C" NOT NULL,
    creator_id TEXT COLLATE "C" NOT NULL,
    creation_id BYTEA NOT NULL CHECK (length(creation_id) = 32),
    expires_at BIGINT NOT NULL CHECK (expires_at >= 86400),
    UNIQUE (account_id, creator_id, creation_id),
    FOREIGN KEY (account_id, creator_id) REFERENCES devices(account_id, id)
);
