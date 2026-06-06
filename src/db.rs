//! Database initialization for the Aspera backend.
//!
//! Uses SQLite with WAL mode, normal sync, and a busy timeout for concurrent access
//! (important for the writer during submit-tx and download count increments).
//! Runs embedded migrations from ./migrations on startup.

use sqlx::{
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
    SqlitePool,
};
use std::{str::FromStr, time::Duration};

/// Initializes the SQLite connection pool and runs migrations.
/// 
/// The URL should be something like "sqlite:./aspera.db" or "sqlite::memory:" for tests.
/// PRAGMAs are set for good concurrent write performance and to avoid "database is locked" errors.
pub async fn init_db(url: &str) -> anyhow::Result<SqlitePool> {
    let opts = SqliteConnectOptions::from_str(url)?
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .busy_timeout(Duration::from_secs(5));
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(opts)
        .await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    Ok(pool)
}
