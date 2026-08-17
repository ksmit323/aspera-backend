-- Paid token identity (KTD5): which official stable actually paid.
-- Nullable so pre-migration rows and pending orders load as NULL.
-- token_contract at create stays the USDC denorm; these record the matched log.
ALTER TABLE orders ADD COLUMN paid_token_symbol TEXT;
ALTER TABLE orders ADD COLUMN paid_token_contract TEXT;
