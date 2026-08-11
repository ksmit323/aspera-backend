---
title: Windows Download Backend Platform Binding - Plan
type: feat
date: 2026-08-11
topic: windows-download-backend
artifact_contract: ce-unified-plan/v1
artifact_readiness: implementation-ready
product_contract_source: ce-brainstorm
execution: code
origin: docs/plan/2026-08-11-002-feat-windows-download-backend-plan.md
---

# Windows Download Backend Platform Binding - Plan

## Goal Capsule

- **Objective:** Make a $50 order bind to one platform (linux or windows) at creation, enforce that binding at download, and serve the correct file (tarball vs exe) with existing attempt/expiry rules. (session-settled: strict lock)
- **Product authority:** Order lifecycle (`src/orders.rs`), download handler (`src/download.rs`), config (`src/config.rs`), and DB (`migrations/*.sql`). Sibling frontend plan owns the toggle and guide.
- **Open blockers:** None. Windows exe (`aspera-product-win.exe`) already built and on AWS; infra needs `BINARY_PATH_WINDOWS` set in prod (reported ready). Config already supports optional `BINARY_PATH_WINDOWS`.
- **How This Work Fits Together:** This is the **backend half** of a two-issue split. Frontend half owns UX and platform wiring. This plan owns API contract, persistence, and enforcement. Limits remain per-order global; support swap is the MVP for misclicks.

> **Product Contract preservation:** Unchanged from `requirements-only` enrichment input. No R/A/F/AE IDs were split or renumbered. All product decisions (strict lock, before-pay, pick-one, contact-support swap, per-order global limits, linux backfill) are preserved verbatim.

---

## Product Contract

### Summary

Extend the payment order to carry a **platform** (`linux` | `windows`) chosen before pay. Store it, return it in order status, and require the same value at `GET /api/download`. Serve `binary_path_linux` or `binary_path_windows` accordingly under the existing "3 starts, 24h expiry, 1 success" rules. No new pricing rails; one order = one platform file.

### Problem Frame

Today an order has no platform concept: `POST /api/orders` takes `{wallet_address, chain_id}`, `GET /api/download?token=` defaults to `platform=linux`, and the DB has no platform column. `download.rs` already branches on `?platform=` and `config.rs` already loads `BINARY_PATH_WINDOWS` as `Option<PathBuf>`, but nothing persists the buyer's choice or enforces it. With a Windows binary on the server, the backend must be more than "just an API call": it needs a migration, request/response contract, and a mismatch policy so "pick one at checkout" is real and a wrong download is a clear error rather than a silent wrong file.

### Key Decisions

- **Strict lock: order is bound to chosen platform** — DB stores `platform`, download checks token's order platform equals requested `platform`, mismatch is 409 with `platform_mismatch`. (session-settled: user chose strict after tradeoff walkthrough.)
- **Platform chosen before pay** — New clients must send `platform` at create (frontend sends the toggle value). Code accepts omission and defaults to `linux` with a warn log during rollout (KTD2). (session-settled: user chose before-paying.)
- **One price, one platform** — $50 USDC buys one platform file; same token cannot fetch both. No per-platform SKU in v1. (session-settled: user chose pick-one.)
- **Misclick → contact support in MVP** — No self-serve swap endpoint in v1; support updates the row directly. (session-settled: user chose contact-support swap.)
- **Limits stay per-order global** — 3 download starts, 24h expiry, `download_completed` flag are unchanged and apply to the bound platform, not per-platform separate quotas. (session-settled: user chose per-order global.)
- **Backward compat: old rows default to linux** — Migration backfills `linux`; missing platform in old queries behaves as linux.

### How This Work Fits Together

- **Frontend sibling plan** (`2026-08-11-001-feat-windows-download-frontend-plan.md`) — **Consumes** `platform` on create and `GET /api/download?platform=`; this plan **provides** the contract and enforcement.
- **Existing multi-rail checkout** (`2026-08-01-003-feat-multi-rail-usdc-checkout-plan.md`) — **Unchanged**; `chain_id` binding and verifier stay as-is, `platform` is orthogonal to rail.
- **Download progress plan** (`2026-08-01-002-feat-download-progress-ux-plan.md`) — **Shares** streaming/progress semantics; this plan only adds which file is streamed.
- **Infra** (`BINARY_PATH_LINUX` / `BINARY_PATH_WINDOWS`) — Already in `config.rs`; prod just needs the env set (reported ready). No new infra work in this plan beyond confirming it.

### Actors

- A1. **Buyer** — Creates order with platform, pays, downloads matching file.
- A2. **Buyer with wrong platform choice** — Hits mismatch error, contacts support.
- A3. **Support/operator** — Can correct `platform` via DB/admin before successful download.
- A4. **Existing Linux buyer** — Old orders without platform must still download linux.

### Key Flows

- F1. Create platform-bound order
  - **Trigger:** `POST /api/orders` with `{wallet_address, chain_id, platform}`.
  - **Steps:** Validate platform enum, create pending order with `platform` column, return platform in response.
  - **Outcome:** Order is pending for that platform only.
  - **Covered by:** R1, R2

- F2. Verified payment → token for that platform
  - **Trigger:** `POST /api/orders/{id}/submit-tx` and polling `GET /api/orders/{id}` as today.
  - **Steps:** On-chain verify as today; on `Ok`, mint token as today, persist with platform unchanged.
  - **Outcome:** `GET /api/orders/{id}` returns `platform` plus `download_token` when paid.
  - **Covered by:** R3

- F3. Download correct file
  - **Trigger:** `GET /api/download?token=…&platform=windows`.
  - **Steps:** Validate/normalize requested platform (400 if unknown) → lookup by token (404 if unknown) → compare `order.platform` vs requested (409 on mismatch) → resolve binary path (503 if `binary_path_windows` is `None`) → availability/expiry/limit (410) → open file → atomic `download_count` claim + stream.
  - **Outcome:** Correct binary streams with correct filename; `download_completed` marks after stream.
  - **Covered by:** R4, R5, R6

- F4. Support correction before success
  - **Trigger:** Buyer reports wrong platform before `download_completed=1`.
  - **Steps:** Operator updates `orders.platform` for that id (and only if not completed).
  - **Outcome:** Buyer can then download the other file with same token.
  - **Covered by:** R7

### Requirements

**Order creation**

- R1. `POST /api/orders` request body gains `platform: "linux" | "windows"` (case-insensitive, normalized to lowercase `linux`/`windows` at storage). Contractually required for new clients; code accepts omission and defaults to `linux` with a warn log during rollout (KTD2). Accept `win`/`lin` aliases (KTD5). Unknown value → 400 `{error:"invalid_platform"}`.
- R2. DB `orders` gains column `platform TEXT NOT NULL DEFAULT 'linux'` via migration. New rows store the normalized value; `CreateOrderResponse` includes `platform`. Old rows backfill to `linux`.

**Status and verification**

- R3. `GET /api/orders/{id}` and `POST /api/orders/{id}/submit-tx` success responses include `platform`. Polling re-verify logic is unchanged; `platform` is passthrough.

**Download enforcement**

- R4. `GET /api/download?token=…&platform=…` requires platform that matches the order's `platform` (after normalization). Missing `platform` defaults to the order's platform only for backward compat with old Linux tokens — or defaults to `linux` if order is old. Mismatch → `409 Conflict` with `{error:"platform_mismatch", message:"This order is for windows — you requested linux"}`. Do not consume a download attempt on mismatch.
- R5. File resolution uses the order's platform, not just the query param, to decide `binary_path_linux` vs `binary_path_windows`. If requested platform is `windows` but `binary_path_windows` is `None`, return `503 {error:"platform_unavailable"}` without consuming an attempt. Existing `resolve_product_path` already does this — keep its errors.
- R6. Existing download rules (3 starts, 24h expiry, `download_completed` gating, atomic `WHERE download_count < 3 AND token_expires_at > now`) remain unchanged and apply globally per order. Successful stream still marks `download_completed=1` via `CompletionStream`.

**Ops**

- R7. Support can correct `platform` for an order that is `paid` but not yet `download_completed`. This is a direct DB update in MVP (no new endpoint). If later needed, a follow-up can add `PATCH /api/orders/{id}/platform`.
- R8. `GET /api/rails` is unchanged (platform is orthogonal to payment rails).

**Non-goals**

- R9. No per-platform separate download quotas, no two tokens per order, no pricing change.

### Acceptance Examples

- AE1. Create Windows order
  - **Covers R1, R2.**
  - **Given:** Valid wallet, `chain_id=8453`, `platform=windows`.
  - **When:** `POST /api/orders` with that body.
  - **Then:** 201 returns `platform:"windows"` and persisted row has `platform=windows`.

- AE2. Invalid platform rejected
  - **Covers R1.**
  - **Given:** `platform=macos`.
  - **When:** `POST /api/orders`.
  - **Then:** 400 `invalid_platform`.

- AE3. Download serves correct file and enforces binding
  - **Covers R4, R5, R6.**
  - **Given:** A paid `windows` order with token `t1`.
  - **When:** `GET /api/download?token=t1&platform=windows`.
  - **Then:** 200 with `Content-Disposition` filename `…win.exe` and `Content-Length` of the windows file. When the same token is requested with `platform=linux`, 409 `platform_mismatch` and `download_count` is not incremented.

- AE4. Windows unavailable without consuming attempt
  - **Covers R5, R6.**
  - **Given:** Server started without `BINARY_PATH_WINDOWS`.
  - **When:** `GET /api/download?token=t1&platform=windows`.
  - **Then:** 503 `platform_unavailable` and the order's `download_count` is unchanged.

- AE5. Backward compat for old Linux orders
  - **Covers R2, R4.**
  - **Given:** A pre-migration order row with no explicit platform (backfilled to `linux`).
  - **When:** Buyer calls `GET /api/download?token=oldToken` (no platform) or `platform=linux`.
  - **Then:** 200 with the linux tarball.

- AE6. Status includes platform
  - **Covers R3.**
  - **Given:** A pending/submitted/paid order.
  - **When:** `GET /api/orders/{id}`.
  - **Then:** JSON includes `platform` matching the create value.

### Success Criteria

- SC1. A Windows buyer can complete `POST /api/orders` with `platform=windows`, pay, and `GET /api/download?platform=windows` streams the exe; Linux flow is unchanged.
- SC2. A mismatched platform download returns 409 `platform_mismatch` without burning an attempt.
- SC3. Old orders backfilled to `linux` still download without client changes.

### Scope Boundaries

**This plan delivers**

- `platform` column migration + backfill
- `POST /api/orders` platform validation + storage + response
- `GET /api/orders/{id}` and submit-tx `platform` passthrough
- `GET /api/download` binding enforcement + `platform_unavailable` handling without attempt consumption
- Preservation of existing attempt/expiry/completed semantics

**This plan does NOT deliver**

- Frontend toggle/guide (sibling frontend plan)
- Self-serve `PATCH /api/orders/{id}/platform` (support DB update is MVP)
- Per-platform separate quotas or two tokens per order
- New infra beyond confirming `BINARY_PATH_WINDOWS` env
- Pricing/SKU split per platform

**Natural next candidates**

- `PATCH /api/orders/{id}/platform` for self-serve swap before first download
- Per-platform download metrics / analytics
- Admin endpoint to flip platform with audit log

### Dependencies / Assumptions

- **Dependency:** `config.rs` already loads `BINARY_PATH_WINDOWS` as `Option<PathBuf>` and `AppState.binary_path_windows` exists; no config rewrite needed beyond ensuring prod env is set (reported ready).
- **Dependency:** Frontend sibling will send `platform`; this plan's enforcement has no effect until frontend ships, but is safe to deploy first (old clients without platform behave as linux).
- **Assumption:** `linux` default for old rows is correct; no existing Windows entitlements need reclassification.
- **Assumption:** DLQ for Wayland/session detail stays out of this plan.
- **Cutover note (adversarial #5):** All open `paid` tokens (not yet `download_completed`) become linux-locked on migration. Today any paid token could fetch either file by changing `?platform=` (free choice). After migration, `?platform=windows` on those tokens → 409 unless support flips via `UPDATE ... WHERE status='paid' AND download_completed=0`. Pre-deploy, run `SELECT id, wallet_address, download_count FROM orders WHERE status='paid' AND download_completed=0` and keep support on standby. This is intentional per product decision (old rows = linux).

### Outstanding Questions

**Resolve Before Planning**

- None — product decisions above are settled.

**Deferred to Implementation**

- None remaining — settled in planning: alias tolerance = KTD5 (`win`/`lin`/`""` → canonical); mismatch status = KTD3 (`409` only). Long-term alias deprecation lives under Open Questions.

### Sources / Research

- Order lifecycle: `src/orders.rs` (`CreateOrderRequest`, `Order` struct, `record_order_paid`, `get_order` polling)
- Download handler: `src/download.rs` (`DownloadQuery.platform` default `linux`, `resolve_product_path`, attempt gating, `CompletionStream`)
- Config: `src/config.rs` (`binary_path_linux` from `BINARY_PATH_LINUX`/`BINARY_PATH`, `binary_path_windows: Option<PathBuf>` from `BINARY_PATH_WINDOWS`)
- DB: `migrations/*.sql` (`orders` table, `chain_id`/`token_contract` columns) — next migration adds `platform`
- Infra readiness: Windows exe present as `aspera-product-win.exe` (~112 MB), reported on AWS.

---

## Planning Contract

### Key Technical Decisions

- **KTD1. Platform stored as `TEXT NOT NULL DEFAULT 'linux' CHECK(platform IN ('linux','windows'))` with app-level normalization (session-settled strict lock → DB enforcement).** SQLite has no native enum; the `CHECK` enforces DB-level safety while every write still goes through `normalize_platform()` which lowercases, trims, and maps `win→windows` / `lin→linux` before INSERT. Migration backfills existing rows to `linux` via DEFAULT. The CHECK rejects invalid support SQL (KTD6) and prevents silent fallback to `linux` on read — an invalid `platform` now fails at write time and surfaces as 500 on read instead of serving the wrong file. Rationale: defense in depth — Rust is primary, DB is guardrail; one clause, no extra index.

- **KTD2. `POST /api/orders` `platform` is optional at serde level but required by contract — missing defaults to `linux` for safe rollout.** Product R1 says required; deployability requires old clients (pre-frontend) still create linux orders. Implement `CreateOrderRequest.platform: Option<String>` with `#[serde(default)]`, then in handler: `None → "linux"` (and log a `warn` for observability), `Some(v) → normalize_platform(v)` with `400 invalid_platform` on unknown. Docs advertise field as required; code tolerates omission during rollout. Alternative (strict required) would 400 old clients and block deploy-first safety. Governs R1, R2, F1.

- **KTD3. Mismatch is `409 Conflict` with `platform_mismatch`, not 400.** 409 signals "resource is locked to a different platform" (a state conflict), distinct from generic bad input (400 `invalid_platform` for unknown value) and from service misconfiguration (503 `platform_unavailable`). Body: `{error:"platform_mismatch", message:"This order is for windows — you requested linux", order_platform:"windows", requested_platform:"linux"}`. Extra fields aid frontend error UX without extra lookup. Do not consume a download attempt on 409. Governs R4.

- **KTD4. Download check ordering — omitted platform falls back to order’s bound platform (no 409 on omit); no attempt burned before claim.** On `GET /api/download` the handler must not increment `download_count` on any client or config error. Order: 1) `SELECT * WHERE download_token=?` (404 if unknown) → 2) normalize `order.platform`; if invalid → 500 `internal_error` (never silently fallback to `linux`) → 3) resolve requested: `None` (query param omitted) → use `normalized_order` (bound file, no 409); `Some(v)` → `normalize_platform(v)` else 400 `invalid_platform` → 4) 409 `platform_mismatch` if `normalized_requested != normalized_order` → 5) 503 `platform_unavailable` if `windows` requested but `binary_path_windows is None` → 6) generic availability (`token_invalid` 410 for expired/completed/limit via `download_info`) → 7) open file + metadata (500 on IO) → 8) atomic `UPDATE … WHERE download_completed=0 AND download_count < 3 AND token_expires_at > now` (410 on race). Steps 1–7 return before the claim, so none burns an attempt. Omitted `?platform=` never 409s — explicit wrong value does. File resolution uses the *order's* stored platform (which equals requested after step 4) to pick the path — prevents query-param tampering even if normalization had a bug. Governs R4, R5, R6, F3. Product R4’s “missing → bound file” wins over hard-default-to-linux.

- **KTD5. Alias tolerance mirrors download.rs in create path.** `normalize_platform` accepts `windows`, `win`, `linux`, `lin`, `""` (→ linux) case-insensitively after `trim()`. `POST /api/orders` and `GET /api/download` share the same function to avoid divergent enums. Strict product copy says "linux|windows", but tolerating `win`/`lin` costs one branch and prevents support tickets from copy-paste variants. Unknown values still 400. Governs R1, R4.

- **KTD6. No new endpoint for support swap — direct `UPDATE` with `status='paid' AND download_completed=0 AND download_count=0` guard and audit.** MVP `UPDATE orders SET platform=? WHERE id=? AND status='paid' AND download_completed=0` is run by operator (sqlite3 / admin shell); tighten further to `AND download_count=0` when the buyer hasn’t started any download to prevent delivering two files under one payment while a stream is open (CompletionStream marks `download_completed` only after bytes finish). Operator must run `normalize_platform` first — the DB `CHECK` rejects invalid values. Operator logs `who/when/order_id/from→to` in shell history/incident ticket; a follow-up `PATCH` can add an audit table. No API surface in v1. Governs R7, F4.

- **KTD7. `platform` is passthrough after creation — never mutated by verifier or poll.** `record_order_paid`, `record_order_failed`, and the `get_order` re-verify path do not touch `platform`. Only the create handler and the optional support update write it. This keeps F2 idempotent and avoids accidentally flipping platform on re-poll. Governs R3, SC1.

### High-Level Technical Design

```
Create          Verify              Download
──────          ──────              ────────
Client          Backend             Token
  │               │                   │
  │ POST /orders  │                   │
  │ {wallet,      │                   │
  │  chain_id,    │  INSERT           │
  │  platform}────►  orders(id,       │
  │◄────201────── │   platform,       │
  │  {order_id,   │   chain_id,       │
  │   platform,   │   status=pending) │
  │   sign_msg}   │                   │
  │               │                   │
  │ POST /submit-tx + poll GET /orders/{id}
  │  (verifier as today; platform unchanged) ──► paid + token
  │               │                   │
  │               │           GET /download?token=&platform=  (omit → bound file)
  │               │                │
  │               │            ┌─ SELECT by token → 404 if unknown
  │               │            ├─ 400 if explicit platform unknown
  │               │            ├─ 500 if order.platform invalid (CHECK violation)
  │               │            ├─ 409 if order.platform != requested (explicit only; omitted never 409s)
  │               │            ├─ 503 if windows but BINARY_PATH_WINDOWS=None (not configured)
  │               │            ├─ 410 if expired/completed/limit
  │               │            ├─ 500 if file IO fails (configured but missing on disk)
  │               │            └─ 200 + stream (atomic `WHERE download_completed=0 AND download_count<3 …`)
```

State held in `orders.platform TEXT NOT NULL DEFAULT 'linux' CHECK(platform IN ('linux','windows'))`. Config `AppState.binary_path_linux: PathBuf` + `binary_path_windows: Option<PathBuf>` already exists — no config change. Frontend sends `platform` at create; backend enforcement is deploy-safe (missing → linux). Rolling deploy is safe: `ALTER TABLE … DEFAULT` makes old `SELECT *`/`INSERT` compatible (extra column ignored / DEFAULT used).

### Implementation Units

### U1. Migration + domain type + normalization helper

**Goal:** Add `platform` column to `orders`, backfill old rows to `linux`, and introduce a shared `normalize_platform` helper plus `platform` on the `Order` struct.

**Requirements:** R2

**Dependencies:** None

**Files:**
- `migrations/0004_platform.sql` (create)
- `src/orders.rs` (modify — `Order` struct, `normalize_platform` fn, `download_info` unchanged)
- `src/download.rs` (modify — reuse helper, remove duplicated match)

**Approach:**
1. Create `migrations/0004_platform.sql`: `ALTER TABLE orders ADD COLUMN platform TEXT NOT NULL DEFAULT 'linux' CHECK(platform IN ('linux','windows'));` — SQLite backfills existing rows with DEFAULT and rejects invalid support updates via CHECK. Add comment header mirroring `0003_order_chain.sql`. No index needed (lookups are by `download_token` / `id`, not by platform).
2. In `src/orders.rs`: add `pub platform: String` to `Order` (`sqlx::FromRow` will map the new column). Add `pub(crate) fn normalize_platform(raw: &str) -> Option<String>` that trims, lowercases, matches `""|"linux"|"lin" → Some("linux")`, `"windows"|"win" → Some("windows")`, else `None`. Add unit tests for the helper near the existing `chain` tests or bottom of `orders.rs` under `#[cfg(test)]`.
3. Replace ad-hoc `to_ascii_lowercase` matches in `download.rs::resolve_product_path` and future download mismatch check with calls to `orders::normalize_platform` so both paths share one canonical mapping. Keep `resolve_product_path` for file-resolution errors (503/400) but delegate normalization to the shared helper.
4. Verify `cargo test` still passes on a fresh `sqlite:memory:` DB with migrations applied; existing `SELECT * FROM orders` must continue to work because the new column has a DEFAULT.

**Patterns to follow:** Migration style in `migrations/0003_order_chain.sql` (ALTER TABLE + comment header). Helper placement near `validate_wallet_address` in `orders.rs`.

**Test scenarios:**
- Happy: Fresh migration on empty DB creates `platform` column with default `linux`; `PRAGMA table_info(orders)` shows column.
- Happy: Migration on DB with 2 existing orders backfills both to `linux` without error.
- Happy: `normalize_platform(" Windows ")` → `Some("windows")`; `"LIN"` → `Some("linux")`; `"win"` → `Some("windows")`; `""` → `Some("linux")`.
- Edge: `normalize_platform("  ")` (whitespace) → `Some("linux")` (treated as empty) — deliberate tolerance, matches `resolve_product_path` `""` case.
- Error: `normalize_platform("macos")` → `None`; `"linux "` with trailing space handled by trim, not error.
- Integration: Insert an order via SQL without specifying platform, then `load_order` returns `platform == "linux"`.

**Verification:** `cargo test --release` passes; `sqlite3 aspera.db "SELECT sql FROM sqlite_master WHERE name='orders'"` shows `platform TEXT NOT NULL DEFAULT 'linux' CHECK(platform IN ('linux','windows'))`; `INSERT INTO orders(id,wallet_address,expected_amount,status,created_at,chain_id,platform) VALUES('x','0xab…',50000000,'pending',0,8453,'macos')` fails with CHECK; `cargo sqlx prepare` not needed (runtime queries).

---

### U2. Create-order platform binding

**Goal:** `POST /api/orders` validates, normalizes, persists, and echoes `platform`.

**Requirements:** R1, R2, F1 — Covers AE1, AE2

**Dependencies:** U1

**Files:**
- `src/orders.rs` (modify — `CreateOrderRequest`, `CreateOrderResponse`, `create_order` handler)
- `src/main.rs` (no change, but verify `AppState` already has `binary_path_*` fields)

**Approach:**
1. Change `CreateOrderRequest` from `{wallet_address, chain_id}` to `{wallet_address, chain_id, platform}` where `platform: Option<String>` with `#[serde(default)]` to keep rollout-safe deserialization. Document in code comment that missing defaults to `linux` per KTD2.
2. In `create_order`: after wallet + rail validation, normalize platform: `match &body.platform { None => "linux".into(), Some(v) => normalize_platform(v).ok_or(400)? }`. On `None` from helper, return `400 {error:"invalid_platform", message:"unknown platform '…'; use linux or windows"}` without touching DB. On `None` input (missing), log `tracing::warn!("create_order missing platform, defaulting to linux id={}", id)` for rollout observability. Then gate availability: if `normalized_platform=="windows" && state.binary_path_windows.is_none()` → return `503 {error:"platform_unavailable", message:"Windows build is not configured on this server"}` *before* INSERT — do not take payment for undeliverable artifact (product-lens #4).
3. Extend INSERT to include `platform`: `INSERT INTO orders (id, wallet_address, expected_amount, status, created_at, chain_id, token_contract, platform) VALUES (?,?,?,?,?,?,?,?)` with the normalized value. Bind as 8th param.
4. Extend `CreateOrderResponse` with `platform: String` (serialized as lowercase) and populate from the normalized value. Existing fields (`order_id`, `recipient`, `token_contract`, `chain_id`, `amount_*`, `sign_message`) unchanged.
5. Keep existing error shapes for `invalid_wallet_address` and `unsupported_chain` (400). Add new shapes `invalid_platform` (400) and `platform_unavailable` (503) with same envelope for consistency.

**Patterns to follow:** Existing `create_order` validation early-returns (`HttpResponse::BadRequest().json(…)`), UUID generation, `expected_amount` from `chain::EXPECTED_AMOUNT_MICROS`, and structured `info!` logging including `chain_id`. Mirror the `chain_id` bind pattern from `0003_order_chain.sql` rollout.

**Test scenarios:**
- Covers AE1: `POST /api/orders {wallet: valid, chain_id:8453, platform:"windows"}` → 201, body `platform=="windows"`, DB row `platform=="windows"`, `status=="pending"`.
- Covers AE1 variant: `platform:"Linux"` (capitalized) → 201 with `platform=="linux"` (normalized).
- Covers AE1 alias: `platform:"win"` → 201 with `platform=="windows"` (tolerance via KTD5).
- Backward compat: `POST /api/orders {wallet, chain_id}` with no `platform` key → 201, `platform=="linux"`, no error (rollout safety). Log warning emitted.
- Covers AE2: `platform:"macos"` → 400 `invalid_platform`, no row inserted (check count unchanged).
- Error: `platform:""` (empty string) → 201 with `linux` (empty maps to linux) — deliberate, not 400.
- Error: `platform: 123` (non-string) → serde 400 (actix default) — not our `invalid_platform`, acceptable.
- Validates `chain_id` and `wallet_address` still 400 independently when valid platform supplied (no regression).
- Create-time platform_unavailable: `POST /api/orders {wallet, chain_id:8453, platform:"windows"}` when server started without `BINARY_PATH_WINDOWS` → 503 `platform_unavailable`, no row inserted.
- Integration: Create order with `windows`, then `GET /api/orders/{id}` returns same `platform` (links to U3 but proves persistence).

**Verification:** `curl -X POST localhost:3001/api/orders -H 'Content-Type: application/json' -d '{"wallet_address":"0x…","chain_id":8453,"platform":"windows"}'` returns 201 with platform; repeat with `"macos"` returns 400; repeat without platform returns 201 linux; `sqlite3 aspera.db "SELECT platform FROM orders ORDER BY created_at DESC LIMIT 3"` shows normalized values.

---

### U3. Status + submit-tx platform passthrough

**Goal:** Every order-status surface includes `platform` as passthrough, never mutated by verification.

**Requirements:** R3, F2 — Covers AE6

**Dependencies:** U1, U2

**Files:**
- `src/orders.rs` (modify — `order_status_json`, `order_status_json_with_progress`, `submit_tx` success paths, `get_order`)
- `src/verifier.rs` (no change)

**Approach:**
1. Extend `order_status_json` and `order_status_json_with_progress` to include `"platform": order.platform` (clone the String) alongside existing keys (`order_id`, `status`, `download_token`, `download_available`, `downloads_remaining`, `chain_id`, plus optional `confirmations`). This makes `GET /api/orders/{id}` return platform in all states (pending/submitted/paid/failed).
2. In `submit_tx`: ensure both success branches (`Pending -> 202`, `Ok -> 200`) include `"platform": order.platform` (or from the freshly loaded order after `record_order_paid`). The `Pending` branch currently returns `{status, message, confirmations, confirmations_required, chain_id}` — add `platform`. The `Ok` branch returns `{status, download_token, expires_at, download_available, downloads_remaining}` — add `platform` (and optionally `chain_id` for symmetry). Do not add platform to the `Failed (422)` body unless trivial (failure body is `{status:"failed", message:reason}` — keep as-is, but ensure polling after failure still shows platform via `get_order`).
3. Ensure `record_order_paid` / `record_order_failed` are not modified to touch `platform`. Polling re-verify in `get_order` (the `Submitted` branch) already reuses `order_status_json_with_progress`, so platform will appear on poll-pending and poll-paid transitions automatically.
4. Add a comment near `Order` struct noting `platform` is write-once at create (and support `UPDATE` guard) and read-only thereafter.

**Patterns to follow:** Existing `order_status_json` helper centralizes the shape; keep that single source of truth rather than ad-hoc `json!` in each handler.

**Test scenarios:**
- Covers AE6 (pending): After U2 create, `GET /api/orders/{id}` → 200 with `platform=="windows"` and `status=="pending"`, `download_token==null`.
- Covers AE6 (submitted): `POST /api/orders/{id}/submit-tx` with bad tx (pending) → 202 with `platform=="windows"` and `confirmations` fields preserved.
- Covers AE6 (paid): Mock verifier success (via wiremock or direct `record_order_paid` path in unit test) → `GET /api/orders/{id}` returns `platform=="windows"` plus `download_token` non-null, `download_available==true`.
- Edge: Paid Linux order returns `platform=="linux"`; paid Windows order returns `"windows"` — both via same code path.
- Invariant: Polling a `submitted` order twice does not change `platform` (write-once check).
- Regression: `GET /api/rails` still returns 200 without `platform` key (orthogonal).

**Verification:** Create orders for both platforms, hit `GET /api/orders/{id}` in each state and assert `platform` key present and correct; run `cargo test --release` (existing verifier tests unrelated to platform should still pass).

---

### U4. Download enforcement — strict lock, correct file, no attempt burned

**Goal:** `GET /api/download?token=…&platform=…` enforces `order.platform == requested`, serves the correct file, and never increments `download_count` on 400/409/503/410.

**Requirements:** R4, R5, R6, F3 — Covers AE3, AE4, AE5

**Dependencies:** U1, U2

**Files:**
- `src/download.rs` (modify — `DownloadQuery`, `resolve_product_path`, `download` handler ordering)
- `src/orders.rs` (reuse `normalize_platform` — no structural change)
- `src/config.rs` (no change — already exposes `binary_path_linux` + `binary_path_windows`)
- `src/chain.rs` (no change — constants already defined)

**Approach:**
1. Change `DownloadQuery` to `platform: Option<String>` with `#[serde(default)]` then in handler *after* token lookup resolve requested: `let normalized_requested = match &query.platform { None => normalized_order.clone(), Some(v) => orders::normalize_platform(v).ok_or(400)? }` — omitted `?platform=` falls back to the order's bound platform (no 409; token-only URLs still work and serve the bound file). Explicit `?platform=linux` on a windows order still 409s. This aligns with Product R4’s “missing → bound file”. Normalize before DB would save a query on garbage input but can’t handle the fallback, so validation happens after `SELECT`.
2. First `SELECT * FROM orders WHERE download_token = ?`: if `None` → 404 as today (no platform validation before this — saves no work anyway).
3. Normalize `order.platform` via `orders::normalize_platform(&order.platform)`; if `None` → `500 {error:"internal_error", message:"corrupt platform in order"}` (never `unwrap_or("linux")` — CHECK prevents invalid writes, but a corrupt row must surface as 500, not silently serve the wrong file). Then mismatch check: `if normalized_requested != normalized_order { return 409 {error:"platform_mismatch", message: format!("This order is for {} — you requested {}", normalized_order, normalized_requested), order_platform: normalized_order, requested_platform: normalized_requested}}`. Return immediately, *before* any `platform_unavailable` or `token_invalid` or atomic claim, so no attempt burned.
4. Platform-unavailable check next: `let product_path = resolve_product_path(&state, &normalized_requested)` — this already returns 503 `platform_unavailable` if `windows` requested but `state.binary_path_windows` is `None`. Move this call to *after* mismatch check and *before* availability check so the error is specific (503 not 410). On 503, do not increment.
5. Availability check via `orders::download_info(&order)` → if `!available` → 410 `token_invalid` (message: already completed / expired / limit reached). This is after platform checks so platform errors are not masked by 410 when the real problem is mismatch/unavailable. Log at `info` level for 409/503 like existing `download started` log does.
6. Open-before-claim invariant (already in place): `File::open` + `metadata` before `UPDATE download_count`. On IO error → 500, no increment. Then atomic `UPDATE orders SET download_count = download_count + 1 WHERE id=? AND download_completed=0 AND download_count < ? AND token_expires_at > ?` — on `rows_affected==0` → 410 race fallback, on `1` → stream with `CompletionStream`.
7. File resolution correctness: after confirming match, `product_path` is already the correct file for `normalized_requested` (= `normalized_order_platform`), so using it directly is equivalent to "uses order's platform". Add a comment asserting that invariant. Ensure `Content-Disposition` filename comes from `product_path.file_name()` so windows serves `aspera-product-win.exe` and linux serves `aspera-product-linux.tar.gz` / `aspera-product.tar.gz`.
8. Keep existing `Content-Length`, `Cache-Control: no-store`, `Pragma: no-cache` headers and `CompletionStream` that marks `download_completed=1` after full stream — no change to success path beyond which file is opened.

**Patterns to follow:** Existing `download` handler's open-before-claim pattern, `resolve_product_path` error mapping, `tracing::info!` for download start, and `CompletionStream` for deferred completion marking. Reuse `orders::normalize_platform` to avoid duplicated match arms.

**Test scenarios:**
- Covers AE3 happy windows: Create paid `windows` order (via direct DB insert for test harness: `platform='windows', status='paid', download_token='t-win', token_expires_at=now+86400, download_count=0`), start server with both binaries present, `GET /api/download?token=t-win&platform=windows` → 200, `Content-Disposition: attachment; filename="aspera-product-win.exe"`, `Content-Length` == size of `aspera-product-win.exe`, `download_count` becomes 1, `download_completed` still 0 until stream finishes (test via streaming to completion asserts `download_completed==1` after).
- Covers AE3 happy linux: Same with `platform='linux'`, token `t-linux`, `?platform=linux` → 200, filename `aspera-product-linux.tar.gz`.
- Covers AE3 mismatch no burn: `GET /api/download?token=t-win&platform=linux` → 409 `platform_mismatch` with `order_platform:"windows"`, `requested_platform:"linux"`, and `SELECT download_count` still 0 (or still 1 if previous success — unchanged from before the mismatched request). Repeat `?platform=win` (alias) when order is linux → 409 as well? Actually `win→windows` normalized, so linux order + `win` → windows → mismatch 409 correct.
- Covers AE3 alias tolerance: `GET /api/download?token=t-win&platform=Win` (capitalized) → 200 (normalized match).
- Covers AE4 unavailable no burn: Start server with `BINARY_PATH_WINDOWS` unset (restart with env removed) → `GET /api/download?token=t-win&platform=windows` → 503 `platform_unavailable`, `download_count` unchanged (only unset env yields 503; env set but file missing on disk yields 500 `internal_error` after open — also no burn, tested separately). Also `?platform=win` → same 503.
- Covers AE5 backward compat: Insert old-style paid order with `platform='linux'` (backfilled), `GET /api/download?token=oldToken` (no platform param, defaults to linux) → 200 linux tarball. `GET /api/download?token=oldToken&platform=linux` → 200. `?platform=windows` → 409.
- Edge: `GET /api/download?token=t-win&platform=  windows  ` (whitespace padding) → 200 (trim).
- Edge: `GET /api/download?token=t-win&platform=macos` → 400 `invalid_platform`, no increment.
- Edge: Unknown token `?token=bad&platform=linux` → 404 (token lookup is first; platform validation happens after, so garbage platform with unknown token still 404, which is fine — no valid order to mismatch against).
- Edge: Expired token (`token_expires_at = now-1`) + matching platform → 410 `token_invalid` (not 409 — but if both expired and mismatched, 409 wins per KTD4 ordering; document this precedence in test).
- Edge: Completed order (`download_completed=1`) + matching platform → 410, `download_count` unchanged.
- Edge: Limit exhausted (`download_count=3`) + matching platform → 410, no increment beyond 3.
- Integration: After a successful download consumes attempt 1, a subsequent mismatched request still 409 and does not advance to attempt 2.
- Concurrency: Two concurrent valid downloads for same token when `download_count=2` — only one claim succeeds (atomic WHERE clause), other gets 410; mismatch requests concurrent with valid do not affect the count.

**Verification:** Manual harness: insert paid rows for both platforms via `sqlite3`, run server on `sqlite:./aspera.db` with both `BINARY_PATH_*` set, then per-AE `curl -i` checks above and `sqlite3 "SELECT download_count, download_completed FROM orders WHERE id='…'"` after each to prove no burn on errors. `cargo test --release` still passes. `cargo fmt -- --check` and `cargo clippy -- -D warnings` clean.

---

## Verification Contract

**Automated gates (must pass before merge):**
- `cargo fmt -- --check`
- `cargo clippy -- -D warnings`
- `cargo build --release`
- `cargo test --release` — verifier, chain, signature unit tests plus new platform helper tests remain green; migration applies cleanly on fresh `sqlite::memory:` and on a DB seeded with pre-migration rows.
- Migration idempotency: `sqlx migrate run` twice does not error; `PRAGMA table_info(orders)` contains `platform`.
- Manual curl matrix (run against local server with both binaries present and again with `BINARY_PATH_WINDOWS` unset):
  - AE1–AE6 each produce the required status code, body shape, filename, and `Content-Length`.
  - `download_count` queries after each 400/409/503/410 confirm no increment; after 200 confirm +1; after streamed 200 confirm eventual `download_completed=1`.
  - Old Linux order (backfilled) with no `platform` query param returns 200 linux tarball (omitted falls back to bound `linux`, not 409).

**Traceability:**

| Requirement | Units | Acceptance Example | Gate |
|---|---|---|---|
| R1 invalid_platform & R2 default | U1, U2 | AE1, AE2 | cargo test + curl missing/invalid platform |
| R2 migration/backfill | U1 | AE5 | sqlite3 PRAGMA + backfill test |
| R3 status passthrough | U3 | AE6 | curl GET /orders/{id} + submit-tx 202/200 bodies |
| R4 strict lock 409 | U4 | AE3 (mismatch part) | curl mismatch → 409, count unchanged |
| R5 file resolution + 503 | U4 | AE3 (file part), AE4 | curl windows with/without BINARY_PATH_WINDOWS |
| R6 limits preserved | U4 | AE3, AE4 (no burn) | curl after expiry/limit/completed → 410 |
| R7 support swap | KTD6 | F4 | sqlite3 UPDATE ... WHERE status='paid' AND download_completed=0 (AND download_count=0 advisory) |
| R9 no per-platform quota | KTD1, U4 | — | count check shows global per-order |

---

## Definition of Done

- [ ] Migration `migrations/0004_platform.sql` applied; `platform TEXT NOT NULL DEFAULT 'linux' CHECK(platform IN ('linux','windows'))` visible in prod and test DBs; old rows backfill to `linux`; `INSERT ... platform='macos'` fails with CHECK.
- [ ] `POST /api/orders` accepts `platform` (case-insensitive, trim, `win`/`lin` alias), returns normalized `platform` in 201, persists to DB, 400 `invalid_platform` on unknown without inserting, missing → `linux` with warn log.
- [ ] `GET /api/orders/{id}` and `POST /api/orders/{id}/submit-tx` (202 pending, 200 paid) include `platform` mirroring the create value; `download_token` flow unchanged.
- [ ] `GET /api/download?token=&platform=` enforces strict lock: 404 unknown token, 400 explicit unknown platform, 500 corrupt order platform, 409 `platform_mismatch` on explicit mismatch (omitted never 409s — falls back to bound file), 503 `platform_unavailable` if windows but `binary_path_windows` is `None` (not configured) vs 500 if file missing on disk, 410 `token_invalid` if expired/completed/limit, 200 + correct `Content-Disposition` + `Content-Length` + stream on success; U4 ordering (`SELECT` → validate explicit → 409 → 503 → 410 → open → claim) guarantees no `download_count` increment on 400/409/503/410, and uses `WHERE download_completed=0 AND download_count < 3 AND token_expires_at > now`.
- [ ] `download_count` atomic claim (`WHERE download_completed=0 AND download_count < 3 AND token_expires_at > now`) and `CompletionStream` → `download_completed=1` semantics preserved; windows and linux files stream with correct filenames (`aspera-product-win.exe` vs `aspera-product-linux.tar.gz`).
- [ ] AE1–AE6 verified via curl + sqlite assertions; backward-compat old Linux order downloads without client change (AE5/SC3).
- [ ] No change to `GET /api/rails`, verifier, or chain pricing rails; `BINARY_PATH_WINDOWS` remains optional in `config.rs`/`AppState` (503 when absent, not a crash).
- [ ] Documentation: README/CODING_STYLE unchanged except `/api/download` platform enforcement is now strict; `.env.example` already documents `BINARY_PATH_WINDOWS`.
- [ ] CI: `cargo fmt`, `clippy -D warnings`, `cargo test --release`, `cargo build --release` green.
- [ ] Deploy-safe: can ship backend before frontend — old clients omitting `platform` get linux behavior; frontend sibling can then send explicit `windows`/`linux`.

---

## Risks & Dependencies

- **Deploy compatibility (no downtime needed).** `ALTER TABLE orders ADD COLUMN platform TEXT NOT NULL DEFAULT 'linux' CHECK(...)` is backward compatible: old `INSERT` without `platform` uses DEFAULT (succeeds), old `SELECT *` → `Order` without `platform` ignores the extra column (`sqlx::FromRow` maps by name, extra columns are ignored — verified against `src/orders.rs:685` + `db.rs`). Risk is only if an operator manually `SELECT platform` on old binary. Mitigation: rolling deploy is safe — deploy new binary which runs `sqlx::migrate!` on startup; no stop-migrate-start window. Still document cutover: `SELECT count(*) FROM orders WHERE status='paid' AND download_completed=0` pre-deploy, and note that those in-flight tokens become linux-locked (see Dependencies cutover note).
- **Empty alias `""` mapping to linux could mask a bug.** Caller sending empty string gets linux rather than 400. Mitigation: intentional — matches existing `download.rs` `""` branch; log at `debug` when empty maps to linux for traceability.
- **Error precedence confusion (409 vs 410).** Caller with expired windows token and mismatched linux param could see 409 while the real block is expiry. Mitigation: KTD4 documents precedence (409 before 410) so platform error is surfaced first; frontend can still surface expiry on a correct-platform retry.
- **Staleness of Windows binary path.** `config.rs` warns if `BINARY_PATH_WINDOWS` file missing at startup but does not crash; runtime `File::open` also 500s with no burn. Mitigation: keep both guards; operator checks startup logs for `WARN BINARY_PATH_WINDOWS …` before shipping windows frontend.

---

## Assumptions

- Existing orders are all `linux` — no reclassification needed (per product assumption).
- Frontend sibling will always send `platform`; missing is only a rollout window — plan's `None→linux` fallback will be removed/linted if strict-required is later enforced.
- DLQ/Wayland details remain out of scope for download (per product).
- Windows NSIS installer at `aspera-product-win.exe` (~112 MB) is the file to serve; no per-file checksum header needed in v1.

---

## Open Questions

- **Alias policy long-term:** Keep `win`/`lin` forever for tolerance, or deprecate after frontend stabilizes? Propose keep — cost is one branch, value is support robustness. Revisit if analytics show no alias hits after 1 month.
- **Support swap UX:** If support tickets spike for misclicks, prioritize `PATCH /api/orders/{id}/platform` with `status='paid' AND download_completed=0 AND download_count=0` guard + audit log as the next follow-up.
- **Audit trail (FYI-2):** MVP support swap has no table; should we add `platform_changes(id, order_id, from_platform, to_platform, changed_by, changed_at)` in a follow-up for compliance? For now, operator shell history + incident ticket is minimal audit.

---

## Sources & Research

- `src/orders.rs:79-104` — `CreateOrderRequest` without platform, `CreateOrderResponse` shape, `validate_wallet_address` pattern.
- `src/orders.rs:116-140` — `Order` struct, `status` as string enum, `download_count`/`download_completed`/`token_expires_at` fields.
- `src/orders.rs:258-336` — `create_order` handler (rail validation, INSERT, 201 response).
- `src/orders.rs:338-545` — `submit_tx` 7-step flow and CAS + verifier.
- `src/orders.rs:554-674` — `get_order` polling re-verify (platform passthrough point).
- `src/download.rs:31-60` — `DownloadQuery` default `linux`, `resolve_product_path` (503 when `binary_path_windows` is `None`, 400 on unknown, trim+lowercase, `""→linux`).
- `src/download.rs:141-288` — `download` handler: token lookup, `download_info` availability, open-before-claim, atomic `UPDATE download_count`, `Content-Length`/`Content-Disposition`, `CompletionStream`.
- `src/config.rs:25-35,78-107` — `binary_path_linux` (`BINARY_PATH_LINUX`/`BINARY_PATH` fallback) and `binary_path_windows: Option<PathBuf>` from `BINARY_PATH_WINDOWS`, with startup warns.
- `src/main.rs:33-45` — `AppState` already has both paths, `rails` map, `http_client`.
- `migrations/0001_init.sql,0002_download_completed.sql,0003_order_chain.sql` — migration style (ALTER TABLE ADD COLUMN … DEFAULT …) and `orders` DDL.
- `README.md` — download flow docs and config table for `BINARY_PATH_*`.
- `.env.example` — `BINARY_PATH_LINUX`, `BINARY_PATH`, `BINARY_PATH_WINDOWS` variables already documented.
- `.github/workflows/ci.yml` — CI gates: `cargo fmt -- --check`, `cargo clippy -- -D warnings`, `cargo build --release`, `cargo test --release`.

