-- Multi-rail: each order is bound to one EVM chain for payment verification.
ALTER TABLE orders ADD COLUMN chain_id INTEGER NOT NULL DEFAULT 8453;
ALTER TABLE orders ADD COLUMN token_contract TEXT;

-- Prefer uniqueness per chain for tx_hash (cross-chain hash collision is rare but model-correct).
-- SQLite cannot easily drop a single UNIQUE on tx_hash; recreate if needed later.
-- Keep existing UNIQUE(tx_hash); composite index for lookups.
CREATE INDEX IF NOT EXISTS idx_orders_chain ON orders(chain_id);
