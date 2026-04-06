use sqlx::{PgPool, postgres::PgPoolOptions};
use anyhow::Result;

pub async fn init_db(database_url: &str) -> Result<PgPool> {
    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect(database_url)
        .await?;

    // Run migrations
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await?;

    Ok(pool)
}

/// Create tables if they don't exist (for first-time setup)
pub async fn create_tables(pool: &PgPool) -> Result<()> {
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS payments (
            id SERIAL PRIMARY KEY,
            tx_hash VARCHAR(66) UNIQUE NOT NULL,
            from_address VARCHAR(42) NOT NULL,
            to_address VARCHAR(42) NOT NULL,
            amount VARCHAR(32) NOT NULL,
            block_number BIGINT NOT NULL,
            timestamp TIMESTAMPTZ NOT NULL,
            status VARCHAR(16) NOT NULL DEFAULT 'detected',
            created_at TIMESTAMPTZ DEFAULT NOW(),
            updated_at TIMESTAMPTZ DEFAULT NOW()
        );

        CREATE INDEX IF NOT EXISTS idx_payments_tx_hash ON payments(tx_hash);
        CREATE INDEX IF NOT EXISTS idx_payments_status ON payments(status);
        CREATE INDEX IF NOT EXISTS idx_payments_to_address ON payments(to_address);
        "#
    )
    .execute(pool)
    .await?;

    Ok(())
}
