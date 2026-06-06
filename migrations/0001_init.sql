CREATE TABLE orders (
    id                  TEXT PRIMARY KEY,                -- UUIDv4
    wallet_address      TEXT NOT NULL,                   -- lowercase 0x-prefixed
    expected_amount     INTEGER NOT NULL,                -- micro-USDC: 50_000_000
    status              TEXT NOT NULL DEFAULT 'pending', -- pending|submitted|paid|failed
    tx_hash             TEXT UNIQUE,                     -- lowercase, set on submit
    paid_amount         INTEGER,                         -- micro-USDC actually transferred
    block_number        INTEGER,                         -- block of verified tx
    download_token      TEXT UNIQUE,                     -- 32-byte random, hex
    download_count      INTEGER NOT NULL DEFAULT 0,
    token_expires_at    INTEGER,                         -- unix seconds
    created_at          INTEGER NOT NULL,
    paid_at             INTEGER,
    failure_reason      TEXT
);

CREATE INDEX idx_orders_wallet ON orders(wallet_address);
CREATE INDEX idx_orders_token  ON orders(download_token);
