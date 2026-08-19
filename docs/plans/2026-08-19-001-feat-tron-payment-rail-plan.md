---
title: Tron Payment Rail - Plan
type: feat
date: 2026-08-19
topic: tron-payment-rail
artifact_contract: ce-unified-plan/v1
artifact_readiness: implementation-ready
product_contract_source: ce-brainstorm
execution: code
deepened: 2026-08-19
---

# Tron Payment Rail - Plan

## Goal Capsule

- **Objective:** Add Tron as a backend payment rail so a buyer can pay the $50 order with official Tether USDT on Tron and unlock the download. Checkout UI is not active scope; the API must be complete enough that a frontend issue immediately after can consume it.
- **Product authority:** This Product Contract. Planning Contract owns adapter, identity codec, TIP-191, solidification, and API kind fields. Surrounding areas (checkout UI, Solana) are not active scope.
- **Open blockers:** None.
- **Execution profile:** Code. Add a Tron-only adapter beside the existing EVM payment machine. Do not fold Tron into `RAIL_DEFS`. Do not invent a generic non-EVM family. Prefer failing identity and verify tests before wiring orders.
- **Stop conditions:** Stop if the pinned Tron USDT contract is not the token wallets actually send. If JSON-RPC receipts cannot identify payer, recipient, and official USDT, keep R3–R4 and switch only the verify transport to walletsolidity HTTP (KTD6).
- **Tail ownership:** Implementer owns tests, docs, Tron RPC / recipient / optional API-key config, and leftover experimental code. Frontend checkout is a later issue.

> **Product Contract preservation:** restructured, no scope change: Outstanding Questions (confirmation, kind fields, env, JSON-RPC round-trip) resolved into KTD2–KTD7. R/A/F/AE IDs unchanged.

---

## Product Contract

### Summary

A buyer can pay the $50 order with official Tether USDT on Tron.
The four EVM rails stay unchanged.
Tron is a listed, payable adapter with `T…` addresses, TIP-191, a separate recipient, and an explicit rail kind for the next frontend.

### Problem Frame

USDT on Tron is one of the largest dollar-token rails in use, and the product already lists “Add tron” next to Solana.
Every current rail is EVM-shaped: numeric chain id, `0x` wallets, one `0x` recipient, EIP-191, and ERC-20 Transfer-log verify.
A buyer who holds USDT on Tron cannot pay without leaving Tron.
Tron is not a fifth EVM L1/L2. TVM addresses, signing, and RPC do not fit that machine as a new row.

<!-- ce-section: work-relationships -->
### How This Work Fits Together

This plan owns **backend Tron** as a payment rail: create, prove-control, verify official USDT, list the rail with kind metadata.
The broader split is the current understanding, not a committed roadmap.

- **Frontend checkout for Tron** — **Depends on** this plan advertising Tron as Tron-shaped (kind, address format, signing, USDT identity) and accepting `T…` wallets. **Can proceed independently** after this ships. Not active scope here.
- **Existing USDT-on-EVM rails** (`docs/plans/2026-08-17-001-feat-usdt-payment-backend-plan.md`) — **Shares** the order lifecycle and $50 / 50-whole-token rule. **Can proceed independently**; this plan must not change those rails' pay rules.
- **Windows download platform binding** (`docs/plan/2026-08-11-002-feat-windows-download-backend-plan.md`) — **Shares** the order lifecycle; platform stays orthogonal to chain family.
- **Solana** (`notes/todo.md`) — later candidate. **Does not share** this Tron adapter. Not active scope here.

### Key Decisions

- **Tron-only adapter** — not a family seam and not a fifth EVM row. (session-settled: user-approved — chosen over family seam and pretend-EVM: Solana would not share this shape; `T…` addresses and TIP-191 do not fit the current table.) Governs R1, R12.
- **Fully listed and payable** — not a hidden or flagged experiment. (session-settled: user-directed — chosen over a hidden or flagged rail: frontend follows immediately.) Governs R8.
- **Explicit rail kind** — not a magic chain id. (session-settled: user-approved — chosen over chain-id-as-signal: the next UI must not special-case a number.) Governs R9.
- **Frontend UI later** — this work is backend readiness. (session-settled: user-directed — chosen over bundling checkout now: backend first, UI right after.)
- **USDT-only on Tron** — leftover Circle USDC stays out. (session-settled: user-approved — chosen over also accepting leftover USDC: Circle stopped minting USDC on Tron.) Governs R2, R10.
- **`T…` product identity** — hex stays an RPC concern. Governs R5.
- **TIP-191 prove-control** — TronLink `signMessageV2`, not Ethereum `personal_sign`. Governs R6.
- **Separate Tron recipient** — not derived from the EVM recipient as a product rule. Governs R7.
- **On-chain Transfer-log verify, no indexer** — same matching idea as EVM, against Tron JSON-RPC; walletsolidity HTTP is the implementation fallback if that transport cannot identify payer, recipient, and official USDT (KTD6). Governs R3, R4.

### Actors

- A1. **Tron USDT buyer** — Holds official Tether USDT on Tron and wants to pay the $50 order there.
- A2. **Failed Tron payer** — Sends an unofficial same-ticker token, underpays, pays on another chain, or uses an EVM wallet/signature on a Tron order.
- A3. **EVM buyer** — Pays on Base, Ethereum, Arbitrum, or BNB as today.
- A4. **Next frontend** — Consumes rails listing and create-order to offer Tron without hardcoding Tron internals.

### Key Flows

```mermaid
flowchart TB
  create[Create order on Tron] --> pay[Buyer sends official USDT on Tron]
  pay --> submit[Submit tx plus TIP-191 signature]
  submit --> match{Official Tether USDT, 50+, from order T wallet to Tron recipient?}
  match -->|no| fail[Order stays unpaid]
  match -->|yes| paid[Order paid; download token]
```

- F1. Pay with official USDT on Tron
  - **Trigger:** A1 creates a Tron-bound order, sends official Tether USDT, and submits the tx with a TIP-191 signature.
  - **Actors:** A1
  - **Steps:** Order binds to Tron. Signature recovers to the order's `T…` wallet. Verifier finds a Transfer of at least 50 official Tether USDT to the Tron recipient from that wallet, under this rail's confirmation rule. Order is marked paid and recorded as USDT.
  - **Outcome:** Download token is issued as today.
  - **Covered by:** R1, R2, R3, R5, R6, R7, R11

- F2. Discover Tron as a rail
  - **Trigger:** A4 asks which payment rails exist.
  - **Actors:** A4
  - **Steps:** Rails listing includes Tron when enabled, with kind plus enough to choose address format and signing, and with official USDT identity and decimals.
  - **Outcome:** The next frontend can offer Tron without a magic chain id or hardcoded contract.
  - **Covered by:** R8, R9

- F3. Reject a non-qualifying Tron payment
  - **Trigger:** A2 submits a tx or signature that is not 50+ official Tether USDT on Tron from the order wallet, or uses EVM identity/signing on a Tron order.
  - **Actors:** A2
  - **Steps:** Unofficial tickers, underpays, other-chain transfers, `0x` wallets, and EIP-191 signatures do not pay a Tron order.
  - **Outcome:** Order stays unpaid with a failure the existing submit/poll path can surface.
  - **Covered by:** R4, R5, R6

- F4. EVM checkout unchanged
  - **Trigger:** A3 creates and pays an order on an existing rail.
  - **Actors:** A3
  - **Steps:** Same `0x` wallet, EIP-191, EVM recipient, and official USDC-or-USDT accepted set as today.
  - **Outcome:** Pay and download behave as before this ships.
  - **Covered by:** R12, R13

### Requirements

**The rail**

- R1. Tron is an enabled payment rail that can be turned on independently of Base, Ethereum, Arbitrum, and BNB Chain.
- R2. A Tron-bound order accepts only official Tether USDT on Tron.

**What counts as paid**

- R3. A submitted Tron transaction pays the $50 order when it includes a Transfer of at least 50 whole tokens of official Tether USDT to the Tron recipient from the order wallet. Overpay of that token still pays.
- R4. Unofficial same-ticker tokens, underpays, and payments on a different chain than the order do not pay.

**Identity and proof**

- R5. On Tron orders, the buyer wallet and the recipient are Tron Base58 `T…` addresses.
- R6. Submitting a Tron order requires TIP-191 proof that the signer controls the order wallet. EIP-191 does not satisfy a Tron order.
- R7. Tron transfers credit a separately configured Tron recipient. They do not credit the EVM recipient.

**Frontend-ready API**

- R8. When the Tron rail is enabled, the existing rails listing includes it.
- R9. Rails listing and create-order name a Tron rail as Tron-shaped — kind, plus enough for a client to choose address format and signing — so the next frontend does not special-case a chain id. EVM rails remain usable if that metadata is omitted or marked EVM.
- R10. Create-order for a Tron rail describes official USDT (identity, decimals, raw amount) and the Tron recipient. It does not present a USDC projection.

**Recording and compatibility**

- R11. After a successful Tron pay, the order identifies that official USDT arrived.
- R12. EVM rails keep their current wallet format, EIP-191, recipient, accepted set, and pay rules.
- R13. Pending EVM orders created before this ships stay payable under the existing EVM rules. There are no pre-existing Tron orders to migrate.

### Acceptance Examples

- AE1. Official USDT on Tron pays
  - **Covers:** R1, R2, R3, R5, R6, R7, R11
  - **Given:** A pending Tron order for $50 from a `T…` wallet
  - **When:** The buyer submits a confirmed Transfer of 50 official Tether USDT to the Tron recipient from that wallet, with a valid TIP-191 signature
  - **Then:** The order is paid and recorded as USDT, and a download token is issued

- AE2. Overpay still pays
  - **Covers:** R3
  - **Given:** A pending Tron order
  - **When:** The buyer sends 60 official Tether USDT on Tron under AE1's other conditions
  - **Then:** The order is paid

- AE3. Unofficial same-ticker token
  - **Covers:** R4
  - **Given:** A pending Tron order
  - **When:** The buyer sends 50 units of a token named USDT that is not official Tether on Tron
  - **Then:** The order is not paid

- AE4. Underpay
  - **Covers:** R4
  - **Given:** A pending Tron order
  - **When:** The buyer sends 49 official Tether USDT on Tron
  - **Then:** The order is not paid

- AE5. Wrong chain
  - **Covers:** R4
  - **Given:** A pending Tron order
  - **When:** The buyer sends 50 official USDT on an EVM rail
  - **Then:** The order is not paid

- AE6. EVM identity on a Tron order
  - **Covers:** R5, R6
  - **Given:** A client tries to create or pay a Tron order with a `0x` wallet and/or an EIP-191 signature
  - **When:** That request is submitted
  - **Then:** The order is not created as Tron-payable, or the submit fails; it does not pay

- AE7. Rails listing is frontend-ready
  - **Covers:** R8, R9
  - **Given:** Tron and the four EVM rails are enabled
  - **When:** A client fetches the rails listing
  - **Then:** Tron appears, is named Tron-shaped, and lists official USDT with identity and decimals; EVM rails still list as they do today

- AE8. Create-order describes USDT, not USDC
  - **Covers:** R7, R9, R10
  - **Given:** A valid `T…` wallet
  - **When:** The client creates an order on Tron
  - **Then:** The response names Tron-shaped kind, the Tron recipient, and official USDT amount/decimals/identity, with no USDC projection

- AE9. EVM buyer regression
  - **Covers:** R12, R13
  - **Given:** A pending Base order created before or after this ships
  - **When:** The buyer pays 50 official USDC or USDT on Base as today
  - **Then:** The order is paid the same way as before this ships

### Scope Boundaries

- Checkout UI, TronLink wiring, and copy that tells the buyer to pay on Tron — later frontend issue.
- Solana or any other non-Tron chain.
- A generic non-EVM or chain-family framework.
- Treating Tron as another EVM rail in the existing rail table.
- USDC or any non-USDT asset on Tron.
- Auto-swap, bridges, or a third-party processor.
- Changing the $50 price or treating Tron USDT as a different dollar amount.
- Changing EVM wallet validation, EIP-191, or the EVM recipient.

#### Deferred to Follow-Up Work

- Frontend checkout that offers Tron (consumes R8–R10).
- Solana as a later rail with its own adapter.
- Nile / Shasta as listed product rails. Overrides may exist for bring-up; they must not appear on the rails listing.

### Dependencies / Assumptions

- Official Tether USDT on Tron is the TRC-20 contract Tether publishes (`TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t`). Hex and decimals are KTD3.
- Official Tron USDT uses 6 decimals. Fifty whole tokens is `50e6` raw, same $50 product price as other 6-decimal rails.
- Circle discontinued minting USDC on Tron; leftover USDC is not an accepted asset on this rail.
- JSON-RPC does not accept Base58 `T…` addresses; the adapter converts at the RPC boundary. Product identity stays `T…` per R5.
- TIP-191 V2 prefixes messages with `\x19TRON Signed Message:\n` (TronLink `signMessageV2`). Hash bytes are KTD4.
- Tron mainnet's JSON-RPC chain id is `728126428`. Rail kind, not that number, is how clients distinguish Tron (R9). Create still binds by that chain id (KTD2).
- A configured Tron JSON-RPC URL and Tron recipient are required to enable the rail (KTD5).
- Tron credits only after solidification (KTD6). That is this rail's confirmation rule for F1.
- Same-key derivation of a `T…` recipient from the EVM recipient is allowed operationally but is not required.
- Process start still requires the Base rail. R1 means Tron can be on or off beside the EVM rails, not a Tron-only deploy.

### Outstanding Questions

**Deferred to Implementation**

- Exact helper names and whether Transfer-log qualify is extracted from `src/verifier.rs` or called with 20-byte inputs.
- Live JSON-RPC receipt round-trip on the chosen provider. If `log.address` / topics cannot identify official USDT, payer, and recipient, use the KTD6 HTTP decoder without changing R3–R4.
- TronLink argument encoding (plaintext vs hex of the order message). Backend hashes the UTF-8 order message per KTD4. The frontend issue owns how TronLink is called.

**Resolve Before Planning**

None.

### Sources / Research

- Current EVM-only machine: `src/chain.rs`, `src/verifier.rs`, `src/signature.rs`, `src/orders.rs`, `src/config.rs`.
- USDT-on-EVM contract (excluded new chains): `docs/plans/2026-08-17-001-feat-usdt-payment-backend-plan.md`.
- Product intent: `notes/todo.md` (`Add tron`, `Add Solana`).
- Official Tron USDT: [Tether on TRON](https://tron.network/usdt/) (`TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t`).
- Circle discontinued USDC on Tron (2024-02-21): [Circle blog](https://www.circle.com/blog/circle-is-discontinuing-support-for-usdc-on-the-tron-blockchain).
- JSON-RPC, 20-byte log addresses, chain id `728126428`: [JSON-RPC overview](https://developers.tron.network/reference/json-rpc-api-overview), [eth_getTransactionReceipt](https://developers.tron.network/reference/eth_gettransactionreceipt), [java-tron JSON-RPC](https://tronprotocol.github.io/documentation-en/api/json-rpc/).
- Address encoding: [Encoding](https://developers.tron.network/docs/encoding), [Accounts](https://developers.tron.network/docs/account).
- Solidification: [Consensus](https://developers.tron.network/docs/concensus), [Confirmation semantics](https://developers.tron.network/docs/confirmation-semantics), [Exchange wallet](https://developers.tron.network/docs/exchangewallet-integrate-with-the-tron-network).
- TIP-191 / `signMessageV2`: [TronWeb sign and verify](https://tronweb.network/docu/docs/Sign%20and%20Verify%20Message), [TIP-191](https://github.com/tronprotocol/tips/blob/master/tip-191.md).
- TRC-20 Transfer logs: [Event log](https://developers.tron.network/docs/event).

---

## Planning Contract

### Key Technical Decisions

- KTD1. **Parallel Tron slot, not a `RAIL_DEFS` row.** Keep `HashMap<u64, Rail>` EVM-only. Hold Tron as a separate optional rail on `AppState`. Lookup by order `chain_id` `728126428` must hit that slot, not `load_rails`. Folding Tron into `RailDef` cannot boot: every EVM rail fatals without a valid `0x` USDC and USDT. (session-settled: user-approved — instantiates Tron-only adapter over family seam / pretend-EVM.) Governs R1, R12.

- KTD2. **Create still binds by `chain_id`; kind is advertised.** Create request stays `{ wallet_address, chain_id, platform }`. Tron is `728126428`. Listing and create-order add `kind`, `address_format`, and `signing`. Tron: `kind=tron`, `address_format=t_base58`, `signing=tip191`. EVM rails add `kind=evm`, `address_format=evm_hex`, `signing=eip191` so clients branch on kind, not the number. Sort Tron after the existing EVM preference order. (session-settled: user-approved — instantiates explicit rail kind.) Governs R8, R9.

- KTD3. **Pin official Tron USDT and keep `T…` verbatim.** Product identity is checksum-valid Base58Check `T…`. Never lowercase it. Convert to 21-byte (`0x41` + 20) then drop `0x41` for JSON-RPC / ABI compares. Official USDT: `TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t`, 20-byte `0xa614f803b6fd780986a42c78ec9c7f77e6ded13c`, 6 decimals, `$50` = `50_000_000` raw. Optional `USDT_TRON` override replaces only the `T…` contract. Decimals stay 6. Client-visible `tokens[].contract`, `token_contract`, `paid_token_contract`, wallet, and recipient stay `T…`. Governs R2, R5, R10, R11.

- KTD4. **TIP-191 V2 recover, not EIP-191.** Hash `keccak256( utf8("\x19TRON Signed Message:\n") || utf8(decimal_byte_len) || message_bytes )` over the existing order message `aspera order {id}` as UTF-8. Signature is 65-byte `r||s||v` (v 27/28 or 0/1). Recover secp256k1, take keccak last 20 bytes, prepend `0x41`, Base58Check, compare to the order `T…`. Reject EIP-191 and deprecated V1 (`\n32`). Do not reuse `recover_signer`. Governs R6.

- KTD5. **Enable Tron only with RPC plus Tron recipient.** `RPC_URL_TRON` plus a checksum-valid `RECIPIENT_WALLET_TRON` enable the slot. `ENABLE_RAIL_TRON=0|false|no|off` disables it. Missing either omits Tron from listing and create (`unsupported_chain` for `728126428`). Invalid Tron recipient is fail-fast, same class as a bad EVM recipient. Optional `TRON_PRO_API_KEY` is sent as `TRON-PRO-API-KEY` on Tron RPC. Base remains required to boot. Governs R1, R7, R8.

- KTD6. **JSON-RPC Transfer logs, credit only when solidified.** Tron verify talks JSON-RPC `eth_getTransactionReceipt` + `eth_chainId` (submit) + `eth_getBlockByNumber("finalized")`. Do not use FullNode `eth_blockNumber` as the paid gate. Pending until the receipt exists and `tx_block <= finalized`. Then apply the same Transfer-log qualify rules as EVM (topic0 `TRANSFER_TOPIC`, three topics, 20-byte contract/from/to, value ≥ `50e6`) against USDT-only accepted set. Poll keeps `confirmations` / `confirmations_required`: `confirmations=1` and `required=1` once solidified, else `confirmations=0` and `required=1`. Native `POST /walletsolidity/gettransactioninfobyid` is a **second decoder** only if JSON-RPC logs cannot identify payer, recipient, and official USDT. Do not parse HTTP bodies with the JSON-RPC decoder. Do not change EVM `min_confirmations` math. Governs R3, R4.

- KTD7. **Tron create describes USDT; AE6 splits create vs submit.** For a Tron order, `token_contract` / `decimals` / `amount_raw` are official USDT (`T…`, 6, `50000000`). `tokens` is USDT-only. `recipient` is `RECIPIENT_WALLET_TRON`. No USDC object. `0x` wallet on Tron create → `400 invalid_wallet_address`. EIP-191 (or non-V2) on Tron submit → `401 invalid_signature` / `signature_mismatch`. Persist `chain_id=728126428` and the verbatim `T…` wallet. No new migration: `INTEGER` holds the chain id and `TEXT` holds `T…`. Global `UNIQUE(tx_hash)` stays. Normalize Tron tx hashes like EVM (lowercase, `0x` + 64 hex). Governs R5, R6, R7, R10.

### High-Level Technical Design

Orders keep one lifecycle. EVM rails stay in today's map. Tron is a parallel slot keyed by `728126428`.

```mermaid
flowchart LR
  req[Create / submit / poll] --> lookup{chain_id}
  lookup -->|8453 1 42161 56| evm[EVM rails map]
  lookup -->|728126428| tron[Tron adapter slot]
  evm --> evmPay[EIP-191 + 0x recipient + head confirmations]
  tron --> tronPay[TIP-191 + T recipient + finalized + 20-byte logs]
```

Address forms of the same 20 bytes. Product talks only in `T…`.

```mermaid
flowchart TB
  t[T Base58Check product identity] --> chk{Checksum and 0x41 prefix}
  chk -->|fail| reject[Reject]
  chk -->|ok| twenty[20-byte wire form]
  twenty --> rpc[JSON-RPC log.address and topics]
  twenty --> t
```

Tron pay gate. Log matching does not run until the tx is solid.

```mermaid
sequenceDiagram
  participant S as Submit / poll
  participant R as JSON-RPC
  participant M as Transfer matcher
  S->>R: eth_getTransactionReceipt
  alt missing
    R-->>S: Pending
  else reverted
    R-->>S: Failed
  else success
    S->>R: eth_getBlockByNumber finalized
    alt tx_block after solid
      R-->>S: Pending
    else solid
      S->>M: 20-byte USDT Transfer qualify
      M-->>S: Ok USDT or Failed
    end
  end
```

### Implementation Constraints

- Do not add Tron to `RAIL_DEFS` or require USDC on the Tron slot.
- Do not lowercase `T…` addresses.
- Do not reuse `recover_signer` or EVM `min_confirmations` against TronGrid head.
- Do not parse native HTTP JSON with the JSON-RPC receipt decoder.
- In-module `#[cfg(test)]` only. No `tests/` Actix harness.
- No new SQLite migration for this work.
- New crates: `bs58` and `sha2` only, for Base58Check. No Tron SDK.
- Additive JSON only on rails and create-order. EVM pay rules unchanged.
- Do not require live Tron RPC in CI. An ignored live receipt check is optional.

### Sequencing

U1 → U2 and U3 in parallel. U4 after U1+U3. U5 after U2+U3+U4.

---

## Implementation Units

### U1. Tron address codec and official USDT pin

**Goal:** Checksum-valid `T…` identity, 20-byte wire form, and the official USDT pin exist without touching EVM rails.

**Requirements:** R2, R5. KTD3.

**Dependencies:** None.

**Files:**
- `src/tron.rs` (create)
- `src/main.rs` (modify — module)
- `Cargo.toml` (modify — `bs58`, `sha2`)

**Approach:**
1. Add Base58Check decode/encode: 21-byte payload starting `0x41`, SHA-256d checksum, Bitcoin alphabet.
2. Expose 20-byte wire form by dropping the `0x41` prefix. Reject `0x` hex and bad checksums as product identity.
3. Pin chain id `728126428`, USDT `T…` / 20-byte hex / 6 decimals, and `$50` raw via existing `token_amount_raw`.
4. Round-trip tests must preserve checksum case. Never lowercase.

**Patterns to follow:** `AcceptedToken` / `token_amount_raw` in `src/chain.rs`. Keep EVM `validate_wallet_address` untouched.

**Test scenarios:**
- Happy path: official USDT `T…` decodes to 20-byte `0xa614f803b6fd780986a42c78ec9c7f77e6ded13c` and encodes back to the same `T…`.
- Happy path: `$50` raw for 6-decimal USDT is `50_000_000`.
- Edge: a lowercased official USDT string fails checksum and is rejected.
- Error: `0x` + 40 hex is not a valid Tron product address.
- Error: truncated or wrong-checksum `T…` is rejected.

**Verification:** `cargo test` covers `src/tron.rs`. `RAIL_DEFS` length and pins stay four EVM rails.

### U2. TIP-191 V2 recover to `T…`

**Goal:** Recover a TronLink `signMessageV2` signature to a `T…` address over the existing order message.

**Requirements:** R6. KTD4. Covers AE6 submit arm.

**Dependencies:** U1.

**Files:**
- `src/signature.rs` (modify — add Tron recover, do not change EIP-191)
- or `src/tron.rs` (modify — keep recover next to the codec)

**Execution note:** Add a known-good V2 vector (and an EIP-191 mismatch case) before wiring submit.

**Approach:**
1. Hash per KTD4 over `aspera order {id}` UTF-8.
2. Recover with existing `k256` + `alloy_primitives::keccak256`, then KTD3 encode to `T…`.
3. Leave `recover_signer` behavior identical for EVM.

**Patterns to follow:** Known-good vector tests in `src/signature.rs`.

**Test scenarios:**
- Happy path: a V2 signature over `aspera order {uuid}` recovers the signing `T…`.
- Error: the same signature over EIP-191 prefix does not recover that `T…`.
- Error: deprecated V1 `\n32` prefix does not recover that `T…`.
- Error: truncated signature fails recovery.
- Edge: EVM `recover_signer` known-good test still passes.

**Verification:** `cargo test` on the new vector and existing EIP-191 tests.

### U3. Tron rail config and AppState slot

**Goal:** Tron can be enabled independently via RPC + recipient without changing EVM `load_rails`.

**Requirements:** R1, R7, R8. KTD1, KTD5.

**Dependencies:** U1.

**Files:**
- `src/config.rs` (modify)
- `src/main.rs` (modify — `AppState`)
- `.env.example` (modify)

**Approach:**
1. Load optional Tron slot per KTD5. Do not insert it into the EVM `HashMap`.
2. Lookup helper: EVM ids use today's map; `728126428` uses the Tron slot.
3. Parse enablement and `T…` recipient into a `Result` helper so unit tests do not need `process::exit`. `from_env` still exits on invalid Tron recipient when RPC is set.
4. Startup log names Tron when enabled. Base still required.
5. Document `RPC_URL_TRON`, `RECIPIENT_WALLET_TRON`, `ENABLE_RAIL_TRON`, `USDT_TRON`, optional `TRON_PRO_API_KEY`.

**Patterns to follow:** `resolve_rpc` / `ENABLE_RAIL_*` / fail-fast address checks in `src/config.rs`.

**Test scenarios:**
- Happy path: RPC + valid `T…` recipient produces an enabled Tron slot with official USDT.
- Edge: `ENABLE_RAIL_TRON=0` omits the slot even when RPC is set.
- Error: RPC set and invalid Tron recipient is a startup failure.
- Edge: no Tron RPC → no Tron slot; EVM rails still load.
- Edge: Base missing still prevents boot.

**Verification:** Config unit tests or documented fail-fast. EVM `load_rails` tests unchanged.

### U4. Solidified Transfer-log verify on Tron JSON-RPC

**Goal:** A Tron receipt pays only when it is solidified and any one official USDT Transfer meets R3.

**Requirements:** R3, R4. KTD3, KTD6. Covers F1, F3, AE1–AE5.

**Dependencies:** U1, U3.

**Files:**
- `src/verifier.rs` (modify — share log-qualify, do not change EVM head-depth)
- `src/tron.rs` or `src/tron_verify.rs` (create/modify — Tron receipt + finalized gate)

**Execution note:** Add failing wiremock cases for not-yet-solid, unofficial ticker, and underpay before changing the matcher. If a live JSON-RPC USDT receipt cannot round-trip 20-byte logs, switch this unit to the HTTP decoder only.

**Approach:**
1. Fetch receipt and finalized block per KTD6. Pending on missing receipt or `tx_block > finalized`.
2. Require JSON-RPC `status` success. Then qualify logs with 20-byte USDT / payer / recipient and `50e6`.
3. Reuse EVM Transfer-topic decode. Convert order `T…` to 20-byte before compare.
4. Keep EVM `verify_tx` confirmation math unchanged.
5. walletsolidity HTTP fallback is a separate decoder, same qualify rules.

**Patterns to follow:** `mount_receipt` / `transfer_log` / any-sufficient scan in `src/verifier.rs`.

**Test scenarios:**
- Covers AE1. Solid 50 official USDT Transfer from payer to recipient → Ok USDT.
- Covers AE2. Solid 60 official USDT → Ok.
- Covers AE3. Solid 50 unofficial same-ticker → Failed.
- Covers AE4. Solid 49 official USDT → Failed.
- Edge: receipt success but `tx_block` after finalized → Pending with `confirmations=0`, `required=1`.
- Edge: missing receipt → Pending with `confirmations=0`, `required=1`.
- Edge: `status=0x0` → Failed (reverted).
- Edge: 25 unofficial then 50 official USDT, both solid → Ok as USDT.
- Error: foreign `from` on the only sufficient log → Failed.
- Error: native TRX-shaped receipt (success, no Transfer log) → Failed.
- Integration: existing EVM USDC/USDT wiremock cases still pass.

**Verification:** `cargo test` in verifier/Tron verify modules. Do not un-ignore live RPC tests.

### U5. Orders: kind, Tron create/submit/poll, advertise USDT

**Goal:** Listing and checkout APIs can complete a Tron USDT pay and leave EVM checkout unchanged.

**Requirements:** R5–R13. KTD2, KTD5, KTD7. Covers F2, F4, AE6–AE9.

**Dependencies:** U2, U3, U4.

**Files:**
- `src/orders.rs` (modify)
- `README.md` (modify)

**Approach:**
1. `GET /api/rails`: add KTD2 kind fields on every rail; include Tron last when the slot is enabled; Tron `tokens` is USDT-only as `T…`.
2. Create: if `chain_id == 728126428`, validate `T…` (no lowercase), write USDT identity and Tron recipient, return KTD7 fields. Else today's EVM path.
3. Submit/poll: Tron orders use KTD4 recover, Tron recipient, U4 verify. EVM orders keep EIP-191 and `state.recipient_address`.
4. Paid persist: `paid_token_symbol=USDT`, `paid_token_contract` as `T…`.
5. Lookup uses KTD1 helper so Tron poll does not miss the EVM map.
6. README: Tron enablement, `T…` recipient, USDT-only, kind metadata, solidification. Existing EVM path still documented as valid.

**Patterns to follow:** `list_rails` additive JSON, `verify_order_on_rail`, `record_order_paid`, in-memory `FromRow` tests in `src/orders.rs`.

**Test scenarios:**
- Covers AE7. Listing with Tron enabled includes Tron as `kind=tron` with USDT `T…` + decimals, and EVM rails as `kind=evm` with today's tokens.
- Covers AE8. Create on `728126428` with a valid `T…` returns Tron recipient, USDT `token_contract` / `amount_raw` / `decimals`, `kind=tron`, and no USDC token.
- Covers AE6. Create on Tron with `0x` wallet → `400 invalid_wallet_address`; no row.
- Covers AE6. Submit on a Tron order with EIP-191 → `401`; order not paid.
- Happy path: TIP-191 + solid USDT verify records paid USDT `T…` and issues a download token.
- Covers AE9. Base create/submit still uses `0x`, EIP-191, EVM recipient, and USDC-or-USDT set.
- Edge: create `728126428` when Tron slot is off → `unsupported_chain`.
- Edge: listing without Tron RPC omits Tron and still lists enabled EVM rails.
- Error: Tron submit still CAS / `tx_already_claimed` on duplicate `tx_hash`.

**Verification:** `cargo test` including existing order/download tests. README names the Tron env vars.

---

## Verification Contract

| Gate | Command | Proves |
|---|---|---|
| Unit + integration | `cargo test --release` | U1–U5 scenarios; EVM USDT/USDC and download tests stay green |
| Lint | `cargo clippy -- -D warnings` | No new warnings |
| Format | `cargo fmt -- --check` | CI format gate |
| CI | `.github/workflows/ci.yml` (`fmt`, `clippy`, `build --release`, `test --release`) | Same gates as every backend PR |

Live Tron RPC is optional and not a done gate.

---

## Definition of Done

- R1–R13 and AE1–AE9 are implemented or covered by the tests named on U1–U5.
- EVM create/rails/submit/poll still work without a client change except additive `kind` fields they may ignore.
- A Tron order pays only with solidified official USDT to the Tron recipient from a TIP-191-proven `T…` wallet.
- `cargo test --release`, `cargo clippy -- -D warnings`, and `cargo fmt -- --check` pass.
- README documents Tron enablement and that checkout UI is a later issue.
- Abandoned experimental code from the run is removed.

**Per unit**
- U1: `T…` codec + official USDT pin + raw math tested.
- U2: V2 recover tested; EIP-191 still works.
- U3: enable/disable/fail-fast slot tested; Base still required.
- U4: solid + Transfer-log matcher tested; EVM verifier unchanged.
- U5: listing/create/submit/poll branch tested; AE9 green.

---

## System-Wide Impact

- **Public checkout API.** Additive `kind` / `address_format` / `signing` on rails and create-order. EVM `tokens` and USDC projection stay. Clients that ignore unknown fields keep working. A rails-driven UI that assumes every rail is `0x` + EIP-191 will offer Tron and fail until the frontend issue reads `kind` and skips or implements it. Do not enable `RPC_URL_TRON` in production in front of that UI unless the UI can ignore `kind=tron`.
- **Recipient.** Second configured address, used only for Tron orders. EVM `RECIPIENT_WALLET` unchanged.
- **Persistence.** No migration. Tron rows store `chain_id=728126428` and `T…` text. Global `tx_hash` uniqueness unchanged.
- **Unchanged.** Download, platform lock, EVM signature, EVM confirmation depths, EVM accepted set.
- **Config.** New Tron env vars. TronGrid may require an API key header in production.
- **Failure propagation.** Unpaid Tron paths stay on submit/poll (`422` / `failure_reason` / Pending). A not-yet-solid receipt is Pending, not Failed.

---

## Risks & Dependencies

- **Using EVM head confirmations on TronGrid.** Credits before solidification. Mitigation: KTD6 finalized gate and U4 not-yet-solid test.
- **Lowercasing `T…`.** Silent checksum corruption. Mitigation: U1 reject-lowercase test and U5 create must not call `to_lowercase` on Tron wallets.
- **Stuffing Tron into `RAIL_DEFS`.** Startup fatal or fake USDC. Mitigation: KTD1 and U3 separate slot.
- **Comparing `T…` or `41…` to JSON-RPC `log.address`.** False unpaid. Mitigation: KTD3 20-byte matcher tests.
- **EIP-191 on Tron submit.** Buyer cannot prove the wallet. Mitigation: KTD4 and AE6.
- **Wrong USDT pin.** Mitigation: KTD3 official `T…`; stop condition if wallets send another contract.
- **TronGrid rate limits.** Mitigation: optional API key header; poll on block time, not sub-second.
- **TronLink hex vs UTF-8.** Mitigation: backend pins UTF-8 order message; frontend issue owns wallet call encoding.
- **Buyer has no TRX for energy.** Transfer never appears. Mitigation: backend stays unpaid/Pending as today; frontend follow-up owns the copy.

## Alternative Approaches Considered

- **Family seam (EVM vs other) now.** Rejected in product. Solana would not share TVM/JSON-RPC. Extra abstraction with one adapter.
- **Fifth `RailDef` row pointed at Tron JSON-RPC.** Smallest diff, cannot boot without fake USDC, and still needs T addresses, TIP-191, and a Tron recipient.
- **Copy EVM `min_confirmations` (2–3) onto Tron head.** Faster checkout, credits before official finality. Rejected for KTD6 after official solidification guidance.
- **Require `kind` on create request.** Stronger than R9 needs. Existing create key is `chain_id`; kind on the response is enough for the next UI.

## Documentation / Operational Notes

- Document Tron env vars in `.env.example` and README.
- Rolling deploy is safe: additive JSON, no migration. Old binaries ignore extra fields and treat `728126428` as `unsupported_chain`.
- Operators must fund a Tron address that can receive TRC-20 USDT. It is a different string from `RECIPIENT_WALLET`.
- Production TronGrid JSON-RPC should send `TRON-PRO-API-KEY`.
- Nile/Shasta USDT contracts are not the mainnet pin. Do not list them.
