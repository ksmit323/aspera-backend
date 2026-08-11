-- Platform binding: each order is bound to one platform file (linux | windows).
-- Backfills existing rows to 'linux' (all historical orders are linux).
-- CHECK enforces DB-level guard against invalid support updates (KTD1, KTD6).
ALTER TABLE orders ADD COLUMN platform TEXT NOT NULL DEFAULT 'linux' CHECK(platform IN ('linux','windows'));
