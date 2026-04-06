# Aspera Backend

Rust API backend service for the Aspera project.

## Routes

- `GET /health` - Health check
- `GET /api/download?token={token}` - Download handling
- `POST /api/payment/verify` - Payment verification
- `POST /api/webhook/indexer` - Webhook for indexer events

## Development

```bash
# Install Rust (if not already installed)
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

# Run dev server
cargo run

# Build release binary
cargo build --release
```

## Environment Variables

- `PORT` - Server port (default: 3001)

## Deployment

The release binary will be at `./target/release/aspera-backend`
