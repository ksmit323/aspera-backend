---
title: USDT Payment Rails - Plan
type: feat
date: 2026-08-17
topic: usdt-payment-backend
artifact_contract: ce-unified-plan/v1
artifact_readiness: implementation-ready
product_contract_source: ce-brainstorm
execution: code
deepened: 2026-08-17
---

# USDT Payment Rails - Plan

## Goal Capsule

- **Objective:** Make every existing payment rail accept official USDC or official USDT so a $50 order is paid by at least 50 whole tokens of either asset on the order's chain. Checkout UI is not active scope.
- **Product authority:** This Product Contract. Planning Contract owns how rails, verify, and API represent the accepted set. A later frontend issue owns how buyers pick or see USDT.
- **Open blockers:** None.
- **Execution profile:** Code. Extend the existing rail + Transfer-log verify path. Prefer failing tests on U2 before changing the matcher.
- **Stop conditions:** Stop if a pinned USDT contract on a live rail is not the token wallets actually send. Do not invent a second payment machine or lock the invoice to one token.
- **Tail ownership:** Implementer owns tests, docs, and leftover experimental code. Frontend checkout is out of scope.

> **Product Contract preservation:** restructured, no scope change: Outstanding Questions (official addresses; listing / paid-token representation) resolved into KTD1–KTD5. R/A/F/AE IDs unchanged.

---

## Product Contract

### Summary

Every current payment rail (Base, Ethereum, Arbitrum, BNB Chain) will treat official Circle USDC and official Tether USDT as an accepted set.
The buyer still picks a chain.
At least 50 of either official token on that chain pays the $50 order.
The backend names both tokens so a later frontend can show a real choice, and it records which token arrived.

### Problem Frame

Checkout today is one chain plus one USDC contract.
A buyer who holds USDT has to swap first.
If they send official USDT to the same recipient on the same chain, verification fails because only that rail's USDC contract counts.
The product already wants this option (`notes/todo.md`); the gap is that a second official dollar token has no place on a rail.

### Key Decisions

- **Either official stable pays** — mix-ups should still unlock the download. (session-settled: user-directed — chosen over locking the invoice: sending USDC instead of USDT or the reverse still counts if the amount is right.) Governs R3, R4.
- **All four current rails** — USDT is not a one-chain experiment. (session-settled: user-directed — chosen over one-chain or skip-BNB: shipping thinner was confusing and not worth doing.) Governs R1.
- **Accepted set, advertised** — the backend is ready for a later UI, not only silently forgiving USDT. (session-settled: user-approved — chosen over silent accept: list both official tokens and remember which one paid.) Governs R6, R7.
- **Frontend stays a later issue** — this work is backend readiness only. (session-settled: user-directed — chosen over bundling checkout UI now: token picker is a separate issue.)
- **USDT in addition to USDC** — keep the existing USDC path. (session-settled: user-directed — chosen over replacing USDC: buyers who already pay USDC must keep working.) Governs R9.
- **Official contracts only** — ticker text is not enough. (session-settled: user-approved — chosen over accepting any same-ticker token: only official Circle USDC and official Tether USDT count.) Governs R5.
- **Already-open orders get the same rule** — once this ships, pending orders are not stuck on USDC-only. (session-settled: user-approved — chosen over new-orders-only: the either-token rule applies to existing pending orders on their bound chain.) Governs R8.

<!-- ce-section: work-relationships -->
### How This Work Fits Together

This plan owns **backend acceptance** of official USDT beside official USDC on the rails that already take USDC.
The broader two-issue split is the current understanding, not a committed roadmap.

- **Frontend checkout / token picker** — **Can proceed independently** after this ships; **Depends on** this plan advertising the accepted set (official contracts and decimals). Not active scope here.
- **Windows download platform binding** (`docs/plan/2026-08-11-002-feat-windows-download-backend-plan.md`) — **Shares** the order lifecycle; platform binding stays orthogonal to which official stable paid.
- **Existing multi-rail USDC checkout** — this plan **extends** it; it does not add chains or change chain binding.

### Actors

- A1. **USDT buyer** — Holds official USDT on an enabled rail and wants to pay without swapping to USDC.
- A2. **Mix-up buyer** — Sends the other official stable than the one they meant.
- A3. **Wrong-token buyer** — Sends a non-official same-ticker token, or underpays, or pays on the wrong chain.
- A4. **Existing pending buyer** — Created an order before this ships and has not yet paid.

### Key Flows

```mermaid
flowchart TB
  tx[Buyer submits a tx on the order chain] --> xfer[Transfer to recipient from order wallet]
  xfer --> official{Official USDC or official USDT on that rail?}
  official -->|no| fail[Order stays unpaid]
  official -->|yes| amt{At least 50 of that one token?}
  amt -->|no| fail
  amt -->|yes| paid[Order paid; record which token]
```

- F1. Pay with official USDT
  - **Trigger:** Buyer on an enabled rail sends official USDT and submits the tx.
  - **Actors:** A1
  - **Steps:** Order is bound to one chain. Verifier finds a Transfer of at least 50 official USDT to the recipient from the order wallet under existing confirmation rules. Order is marked paid and records USDT.
  - **Outcome:** Download token is issued as today.
  - **Covered by:** R1, R2, R3, R7

- F2. Official mix-up still pays
  - **Trigger:** Buyer sends official USDC when they thought they were sending USDT, or the reverse, on the order's chain.
  - **Actors:** A2
  - **Steps:** Same verify path as F1 against the accepted set. The token that actually arrived is recorded.
  - **Outcome:** Order pays if that one official token meets R3.
  - **Covered by:** R3, R7, R9

- F3. Discover accepted tokens
  - **Trigger:** Client asks the backend which payment assets a rail accepts.
  - **Actors:** A1
  - **Steps:** Rails listing returns every accepted official token on each enabled rail, with identity and decimals.
  - **Outcome:** A later frontend can show USDT without hardcoding addresses.
  - **Covered by:** R6

- F4. Reject unofficial, underpay, or wrong chain
  - **Trigger:** Buyer submits a tx that is not 50+ of one official accepted token on the order's chain.
  - **Actors:** A3
  - **Steps:** Verifier does not treat unofficial same-ticker tokens, 25+25 splits, underpays, or other-chain transfers as payment.
  - **Outcome:** Order stays unpaid with a failure the existing submit/poll path can surface.
  - **Covered by:** R2, R4, R5

- F5. Existing pending order
  - **Trigger:** A4 pays after this ships.
  - **Actors:** A4
  - **Steps:** Same accepted-set rule as new orders, on the order's already-bound chain.
  - **Outcome:** Official USDC or official USDT both pay.
  - **Covered by:** R8

### Requirements

**Accepted assets**

- R1. Each currently enabled rail — Base, Ethereum, Arbitrum, and BNB Chain — accepts official Circle USDC and official Tether USDT.
- R2. An order stays bound to the one chain chosen at create. A payment on a different chain does not satisfy it.

**What counts as paid**

- R3. A submitted transaction pays the $50 order when it includes a Transfer of at least 50 whole tokens of one accepted official asset on that chain. Overpay of that same token still pays.
- R4. Amounts split across two tokens do not pay unless one of those tokens by itself meets R3.
- R5. Tokens that merely share a USDC or USDT ticker, but are not the official contract on that rail, do not pay.

**Backend readiness**

- R6. The existing rails listing names every accepted official token on each enabled rail, including contract identity and decimals, so a later frontend can present a choice without hardcoding addresses.
- R7. After a successful pay, the order identifies which official token arrived.

**Compatibility**

- R8. Pending orders created before this ships become payable under R3 on their already-bound chain.
- R9. A buyer who sends official USDC the way they do today still pays. Signature, payer wallet, recipient, price, confirmation depth, and download-token rules stay as they are.

### Acceptance Examples

- AE1. Official USDT on the order's chain
  - **Covers:** R1, R3, R7
  - **Given:** A pending Base order for $50
  - **When:** The buyer submits a confirmed Transfer of 50 official Tether USDT to the recipient from the order wallet
  - **Then:** The order is paid and recorded as USDT

- AE2. Official mix-up
  - **Covers:** R3, R9
  - **Given:** A pending Ethereum order
  - **When:** The buyer submits 50 official Circle USDC (they thought they were sending USDT)
  - **Then:** The order is paid

- AE3. Fifty of one token, not 25+25
  - **Covers:** R4
  - **Given:** A pending order
  - **When:** The submitted tx has 25 official USDC and 25 official USDT to the recipient
  - **Then:** The order is not paid

- AE4. Unofficial same-ticker token
  - **Covers:** R5
  - **Given:** A pending BNB order
  - **When:** The buyer sends 50 units of a token named USDT that is not official Tether on BNB
  - **Then:** The order is not paid

- AE5. Wrong chain
  - **Covers:** R2
  - **Given:** An order bound to Base
  - **When:** The buyer sends 50 official USDT on Ethereum
  - **Then:** The order is not paid

- AE6. Overpay
  - **Covers:** R3
  - **Given:** A pending Arbitrum order
  - **When:** The buyer sends 60 official USDT
  - **Then:** The order is paid

- AE7. Rails listing
  - **Covers:** R6
  - **Given:** All four rails are enabled
  - **When:** A client fetches the rails listing
  - **Then:** Each rail names official USDC and official USDT with contract identity and decimals

- AE8. Existing pending order
  - **Covers:** R8
  - **Given:** A pending order created before this ships, bound to Arbitrum
  - **When:** The buyer later submits 50 official USDT on Arbitrum
  - **Then:** The order is paid

### Scope Boundaries

- Checkout UI, token picker, and copy that tells the buyer to pay in USDT — later frontend issue.
- New chains.
- Other stables (DAI and similar).
- Paying on a different chain than the order.
- Auto-swap, bridges, or a third-party processor.
- Changing the $50 price or treating USDT as a different dollar amount.

#### Deferred to Follow-Up Work

- Frontend checkout that shows USDT as a choice (consumes the advertised accepted set).
- Additional stables on the same accepted-set model.

### Dependencies / Assumptions

- Official USDC on those rails stays the USDC already used today, including Binance-peg USDC on BNB.
- USDT and USDC are treated as 1:1 with the $50 price. Fifty whole tokens of either asset is the pay amount.
- The same recipient wallet receives both tokens.
- Existing per-rail RPCs and confirmation depths stay in force.
- USDT contract pins are KTD1. Tether's integration page lists Ethereum USDT only among these four chains.

### Outstanding Questions

None remaining that block implementation.
Official addresses and listing / paid-token representation are KTD1–KTD5.

### Sources / Research

- Current rails are one `chain_id` plus one USDC contract: `src/chain.rs`, `src/config.rs`.
- Orders denormalize a single token contract at create; verify matches Transfer logs against that contract: `src/orders.rs`, `src/verifier.rs`.
- Rails listing today exposes one USDC address per rail: `src/orders.rs` (`GET /api/rails`).
- Intent already noted: `notes/todo.md`.
- Adjacent platform-binding plan (orthogonal): `docs/plan/2026-08-11-002-feat-windows-download-backend-plan.md`.
- Tether official Ethereum USDT: [tether.to supported protocols](https://tether.to/en/supported-protocols/) (`0xdac17f958d2ee523a2206206994597c13d831ec7`). Tether `transfer()` does not return a bool; this backend already verifies logs, not calldata.

---

## Planning Contract

### Key Technical Decisions

- KTD1. **Pin wallet-canonical USDT per rail** — Ethereum uses Tether's published ERC-20. Base, Arbitrum, and BNB use the explorer/wallet-canonical USDT (same peg convention as today's BNB USDC). (session-settled: user-approved — chosen over requiring a Tether.to listing on every rail: official list only names Ethereum among our four chains.) Governs R1, R5.
  - Ethereum `1`: `0xdac17f958d2ee523a2206206994597c13d831ec7` (6)
  - Base `8453`: `0xfde4c96c8593536e31f229ea8f37b2ada2699bb2` (6)
  - Arbitrum `42161`: `0xfd086bc7cd5c481dcc9c85ebe478a1c0b69fcbb9` (6)
  - BNB `56`: `0x55d398326f99059ff775485246999027b3197955` (18)
  - Optional `USDT_BASE` / `USDT_ETHEREUM` / `USDT_ARBITRUM` / `USDT_BNB` overrides replace only the contract. Decimals stay the KTD1 pin. The override must be the same-decimal official token. Missing USDT is fatal for an enabled rail.

- KTD2. **Advertise additively; keep today's USDC fields** — `GET /api/rails` and create-order keep `usdc` / `token_contract` / rail-level `decimals` / `amount_raw` as the official USDC projection. Add a `tokens` list with symbol, contract, decimals, and `amount_raw` per accepted asset. Create request still has no token picker. (session-settled: user-approved — chosen over replacing the single-token fields: existing USDC clients must keep working.) Governs R6, R9.

- KTD3. **Verify the rail's accepted set, not create-time `token_contract`** — that column stays the USDC denorm written at create. Using it as the exclusive match would leave existing pending rows USDC-only. (session-settled: user-approved — chosen over new-orders-only: already-open orders get the same rule.) Governs R8, R3.

- KTD4. **Any one sufficient official Transfer pays** — scan every log. A log qualifies only if topic0 is `TRANSFER_TOPIC`, it has three topics, its contract is in the rail set, `to` is the recipient, `from` is the order wallet, and value is at least 50 whole tokens of *that* token's decimals. Success if any one log qualifies. A wrong `from`, underpay, Approval, or unofficial contract skips that log and continues. Do not fail the receipt on the first official log. Do not sum two tokens. (session-settled: user-approved — chosen over first-log-wins: a small USDC log plus a full USDT log must still pay.) Governs R3, R4.

- KTD5. **Record paid identity in new columns** — persist symbol and contract of the matching log. Do not overwrite create-time `token_contract`. Convert audit micros with the *matched* token's decimals. Surface the paid token on submit-tx success and order status. Governs R7.

- KTD6. **Decimals live on the token, not only the rail** — Circle rails happen to be 6/6 and BNB 18/18 today. Per-token decimals still own raw-amount math so a later mismatch cannot silently under/over-require. Governs R3, R6.

### High-Level Technical Design

A rail stays one chain. Its accepted set (USDC + USDT) fans out to listing, create, and verify. Create still projects USDC for today's clients.

```mermaid
flowchart LR
  set[Rail accepted set] --> list[Rails listing]
  set --> create[Create-order USDC projection plus tokens list]
  set --> verify[Submit and poll verify]
  verify --> paid[Paid symbol and contract]
```

```mermaid
flowchart TB
  logs[Receipt Transfer logs] --> each{Next log}
  each --> match{Official contract, recipient, payer, at least 50 of that token?}
  match -->|yes| win[Paid as that token]
  match -->|no| each
  each -->|none qualify| fail[Unpaid]
```

Platform binding, signature, recipient, confirmations, and download tokens are unchanged.

### Implementation Constraints

- No new crates. Stay on existing `ethabi` log decode and `wiremock` JSON-RPC tests.
- Additive SQLite migration only, same style as `migrations/0003_order_chain.sql` and `migrations/0004_platform.sql`.
- In-module `#[cfg(test)]` only. There is no `tests/` directory and no Actix HTTP test harness today.
- Do not require a live USDT RPC in CI. Keep the existing ignored live Base USDC test as-is.

### Sequencing

U1 (accepted-set model) → U2 (verifier) → U3 (orders wiring, persist, advertise).

---

## Implementation Units

### U1. Rail accepted-set model and official USDT pins

**Goal:** Each rail carries official USDC and official USDT with per-token decimals, while keeping the existing USDC projection.

**Requirements:** R1, R5. KTD1, KTD6.

**Dependencies:** None.

**Files:**
- `src/chain.rs` (modify)
- `src/config.rs` (modify)
- `.env.example` (modify)

**Approach:**
1. Add a static accepted-token definition (symbol, contract, decimals, optional env override) on each `RAIL_DEFS` entry. USDC first, USDT second, using KTD1 pins. Keep the current `usdc` + `decimals` fields as the USDC projection.
2. Runtime rail holds the resolved token list (lowercased contracts, same validation as today's USDC address check) plus the unchanged USDC projection, RPC, and confirmations.
3. Resolve optional `USDT_*` env overrides like `USDC_*`. An enabled rail with no valid USDT is a startup failure.
4. Startup log prints the full accepted set per enabled rail.

**Patterns to follow:** `RailDef` / `resolve_usdc` / `load_rails` in `src/chain.rs` and `src/config.rs`. BNB USDC comment style for peg tokens.

**Test scenarios:**
- Happy path: $50 raw amount is 50e6 on a 6-decimal token and 50e18 on an 18-decimal token.
- Happy path: each of the four rails has both USDC and USDT in the accepted set, with KTD1 contracts and decimals.
- Edge: unofficial address is not in any rail's set.
- Edge: USDC projection on each rail still matches today's `usdc` / `decimals`.
- Edge: a `USDT_*` override still uses the pinned KTD1 decimals for raw-amount math.

**Verification:** `cargo test` covers the new `src/chain.rs` cases. Config fails fast on a bad USDT address the same way it does for USDC.

### U2. Any-sufficient accepted-set verify

**Goal:** A receipt pays when any one official Transfer meets R3. The result names the token that paid.

**Requirements:** R3, R4, R5. KTD4, KTD6. Covers F1, F2, F4 and AE1–AE4, AE6.

**Dependencies:** U1.

**Files:**
- `src/verifier.rs` (modify)

**Execution note:** Add the failing wiremock cases for 25-then-50 and unofficial ticker before changing the matcher.

**Approach:**
1. Change verify to take the rail's accepted tokens instead of one contract. Return paid raw amount, block, and the matching token's symbol and contract.
2. Implement KTD4: scan all logs; succeed on the first *qualifying* log. Compute expected raw from that token's decimals.
3. Receipt-level only: confirmation, chain-id, receipt status. Payer and value are per-log qualify checks. A log that fails `from` or amount is skipped, not `Failed`.
4. Return `Failed` only when no log qualifies. Keep generic failure copy.

**Patterns to follow:** Existing `wiremock` helpers (`mount_receipt`, `transfer_log`) and `VerifyResult` in `src/verifier.rs`.

**Test scenarios:**
- Covers AE1. 50 official USDT only → Ok, identity USDT.
- Covers AE2. 50 official USDC only → Ok, identity USDC.
- Covers AE3. 25 official USDC and 25 official USDT → Failed.
- Covers AE4. 50 of an unofficial same-ticker contract → Failed.
- Covers AE6. 60 official USDT → Ok.
- Edge: 25 official USDC log first, then 50 official USDT → Ok as USDT.
- Edge: official USDC to the recipient from a foreign payer, then 50 official USDT from the order wallet → Ok as USDT.
- Edge: 50+ official USDT Approval to the recipient from the order wallet → Failed.
- Edge: BNB USDT Transfer of 50e6 raw → Failed; 50e18 raw → Ok as USDT.
- Error: payer mismatch on the only sufficient log → Failed.
- Integration: existing USDC-only wiremock cases still pass.

**Verification:** `cargo test` in `src/verifier.rs`. Do not un-ignore the live Base test.

### U3. Orders: rail-set verify, persist paid token, advertise set

**Goal:** Submit/poll use the rail accepted set. Paid orders store and return which token arrived. Rails and create advertise both tokens without breaking USDC clients.

**Requirements:** R2, R6, R7, R8, R9. KTD2, KTD3, KTD5. Covers F3, F5, AE7, AE8.

**Dependencies:** U1, U2.

**Files:**
- `migrations/0005_paid_token.sql` (create)
- `src/orders.rs` (modify)
- `README.md` (modify)

**Approach:**
1. Additive migration: nullable paid-token symbol and contract on `orders`. Do not change `token_contract` meaning.
2. `verify_order_on_rail` uses the rail accepted set (KTD3), never the create-time `token_contract` as the exclusive match.
3. `record_order_paid` writes paid identity and converts micros with the matched token's decimals.
4. `GET /api/rails` and create-order keep USDC fields and add the `tokens` list (KTD2). Create still writes `token_contract` as USDC.
5. Submit-tx 200 and `GET /api/orders/{id}` include paid identity when paid.
6. After poll-time `record_order_paid`, copy paid symbol and contract onto the in-memory order the same way `paid_amount` is assigned today.
7. README: both official stables on each rail; existing USDC checkout path still valid.
8. New paid columns on `Order` are `Option` so download `SELECT *` still maps NULL.

**Patterns to follow:** `migrations/0004_platform.sql` additive ALTER. Windows-plan additive JSON. `record_order_paid` and in-memory migration test in `src/orders.rs`.

**Test scenarios:**
- Covers AE7. Rails listing for four enabled rails includes USDC and USDT with contract and decimals, and still has the USDC projection fields.
- Covers AE8. An order row that only has create-time USDC `token_contract` verifies against the rail set (unit-level: verify helper is not bound to that column).
- Happy path: paid persist writes symbol and contract; status JSON exposes them when paid and omits or nulls them when pending.
- Edge: old INSERT without paid-token columns still loads after migration (`SELECT *` / FromRow).
- Error: wrong-chain still uses `state.rail(order.chain_id)` only (AE5 remains the existing rail bind).

**Verification:** `cargo test` including the in-memory migration assertion. Create-order response still contains today's `token_contract` as USDC.

---

## Verification Contract

| Gate | Command | Proves |
|---|---|---|
| Unit + integration | `cargo test --release` | U1–U3 scenarios, existing USDC and download tests stay green |
| Lint | `cargo clippy -- -D warnings` | No new warnings |
| Format | `cargo fmt -- --check` | CI format gate |
| CI | `.github/workflows/ci.yml` (`fmt`, `clippy`, `build --release`, `test --release`) | Same gates as every backend PR |

Live RPC (`cargo test -- --ignored`) is optional and not a done gate.

---

## Definition of Done

- R1–R9 and AE1–AE8 are implemented or covered by the tests named on U1–U3.
- Today's USDC create/rails fields still work without a client change.
- A pending pre-change order can be paid with official USDT on its bound chain.
- Paid orders identify which official token arrived.
- `cargo test --release`, `cargo clippy -- -D warnings`, and `cargo fmt -- --check` pass.
- README documents the accepted set.
- Abandoned experimental code from the run is removed.

**Per unit**
- U1: accepted set + KTD1 pins + per-token raw math tested.
- U2: any-sufficient matcher tested, including 25-then-50 and unofficial ticker.
- U3: migration, rail-set verify bind, paid identity, additive listing.

---

## System-Wide Impact

- **Public checkout API.** `GET /api/rails` and `POST /api/orders` stay backward compatible via KTD2. New clients may read the `tokens` list. Today's frontend can ignore it.
- **Paid status surface.** Submit-tx and order poll gain paid-token identity when paid (KTD5). Pending responses stay without a paid asset.
- **Persistence.** Additive nullable columns. Existing `SELECT *` / FromRow mappings must tolerate the new fields. Pre-migration pending rows become USDT-payable through KTD3, not through a backfill of `token_contract`.
- **Unchanged.** Download, platform lock, EIP-191 signature, recipient wallet, confirmation depths, and RPC env vars. No indexer or processor is introduced.
- **Config.** New optional `USDT_*` overrides. An enabled rail without valid USDT fails startup (KTD1), same class of fail-fast as a bad USDC address.
- **Failure propagation.** Unpaid paths stay on the existing submit/poll failure channel. A 25+25 or unofficial ticker is an unpaid order, not a 5xx.

---

## Risks & Dependencies

- **Wrong USDT contract on Base or BNB.** Wallet-canonical pins can drift. Mitigation: KTD1 addresses plus env overrides; stop if a live pay uses a different contract.
- **Implementer copies first-log-wins.** That silently breaks 25-then-50. Mitigation: U2 execution note and the dedicated test.
- **Replacing `usdc` / `token_contract` instead of adding `tokens`.** Breaks today's frontend. Mitigation: KTD2 and U3 tests that assert the USDC projection remains.
- **No new external services.** Same RPCs and recipient wallet.

## Documentation / Operational Notes

- Document optional `USDT_*` overrides in `.env.example`.
- Rolling deploy is safe: additive columns, additive JSON. Old binaries ignore extra columns; new binaries accept USDT on existing pending rows.
- No recipient-wallet change. Operators who want USDT must use a wallet that can hold both tokens (already true for a normal EVM address).
