# Aspera Backend

Rust-based backend for Aspera with EVM USDC payment indexing.

## Features

- **EVM Indexer**: Real-time monitoring of USDC Transfer events via WebSocket
- **Payment Verification**: REST API to verify on-chain payments
- **Multi-chain Support**: Ethereum, Polygon, Arbitrum, Base
- **PostgreSQL Storage**: Persistent payment records with status tracking
- **Background Processing**: Indexer runs as async background task
- **Webhook Support**: External indexer can push events via webhook endpoint

## Architecture

```
┌─────────────┐     WebSocket      ┌──────────┐
│ EVM Node    │◄──────────────────►│ Indexer  │
│ (USDC)      │                    │          │
└─────────────┘                    └────┬─────┘
                                        │
                              ┌─────────▼─────────┐
                              │ PostgreSQL        │
                              │ payments table    │
                              └─────────┬─────────┘
                                        │
                              ┌─────────▼─────────┐
                              │ REST API          │
                              │ /api/payment/     │
                              │ /api/webhook/     │
                              └─────────┬─────────┘
                                        │
                              ┌─────────▼─────────┐
                              │ Frontend          │
                              └───────────────────┘
```

## Quick Start

### Prerequisites

- Rust 1.70+
- PostgreSQL 14+
- EVM RPC endpoint (WebSocket)

### Setup

1. **Copy environment config:**
   ```bash
   cp .env.example .env
   # Edit .env with your settings
   ```

2. **Set up database:**
   ```bash
   createdb aspera
   ```

3. **Configure environment:**
   ```bash
   # Required
   DATABASE_URL=postgres://user:pass@localhost/aspera
   RECIPIENT_WALLET=0xYourWalletAddress
   
   # For indexer
   INDEXER_ENABLED=true
   RPC_URL=wss://ethereum-rpc.publicnode.com
   CHAIN_ID=1
   ```

4. **Run:**
   ```bash
   cargo run --release
   ```

## API Endpoints

### Health Check
```bash
GET /health
```

### Verify Payment
```bash
POST /api/payment/verify
{
  "tx_hash": "0x...",
  "wallet_address": "0x...",
  "chain_id": 1
}
```

### Indexer Webhook
```bash
POST /api/webhook/indexer
{
  "tx_hash": "0x...",
  "from": "0x...",
  "to": "0x...",
  "amount": "49.000000",
  "block_number": 12345678,
  "chain_id": 1
}
```

### Get Payment Status
```bash
GET /api/payments/{tx_hash}
```

## How It Works

1. **Indexer** connects to EVM node via WebSocket
2. Subscribes to USDC `Transfer` events
3. Parses each transfer (from, to, amount)
4. Stores in database with status `detected`
5. Frontend calls `/api/payment/verify` with tx_hash
6. Backend confirms amount matches expected ($49 USDC)
7. Payment marked as `verified`
8. Frontend grants download access

## Configuration

| Variable | Default | Description |
|----------|---------|-------------|
| `PORT` | 3001 | Server port |
| `DATABASE_URL` | - | PostgreSQL connection |
| `INDEXER_ENABLED` | false | Enable background indexer |
| `RPC_URL` | publicnode | WebSocket RPC endpoint |
| `CHAIN_ID` | 1 | EVM chain ID |
| `START_BLOCK` | 0 | Block to start indexing |
| `RECIPIENT_WALLET` | - | Your USDC receiving address |
| `PAYMENT_AMOUNT_USD` | 49.00 | Expected payment amount |

## USDC Contract Addresses

| Chain | Contract Address |
|-------|-----------------|
| Ethereum | `0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48` |
| Polygon | `0x2791Bca1f2de4661ED88A30C99A7a9449Aa84174` |
| Arbitrum | `0xFF970A61A04b1cA14834A43f5dE4533eBDDB5CC8` |
| Base | `0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913` |

## Database Schema

```sql
CREATE TABLE payments (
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
```

## Development

```bash
# Run tests
cargo test

# Check formatting
cargo fmt -- --check

# Run linter
cargo clippy -- -D warnings

# Build release
cargo build --release
```

## License

Private - All rights reserved
