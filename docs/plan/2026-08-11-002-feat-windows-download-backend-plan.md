---
title: Windows Download Backend Platform Binding - Plan
type: feat
date: 2026-08-11
topic: windows-download-backend
artifact_contract: ce-unified-plan/v1
artifact_readiness: requirements-only
product_contract_source: ce-brainstorm
---

# Windows Download Backend Platform Binding - Plan

## Goal Capsule

- **Objective:** Make a $50 order bind to one platform (linux or windows) at creation, enforce that binding at download, and serve the correct file (tarball vs exe) with existing attempt/expiry rules. (session-settled: strict lock)
- **Product authority:** Order lifecycle (`aspera-backend/src/orders.rs`), download handler (`src/download.rs`), config (`src/config.rs`), and DB (`migrations/*.sql`). Sibling frontend plan owns the toggle and guide.
- **Open blockers:** None. Windows exe (`aspera-product-win.exe`) already built and on AWS; infra needs `BINARY_PATH_WINDOWS` set in prod (reported ready). Config already supports optional `BINARY_PATH_WINDOWS`.
- **How This Work Fits Together:** This is the **backend half** of a two-issue split. Frontend half owns UX and platform wiring. This plan owns API contract, persistence, and enforcement. Limits remain per-order global; support swap is the MVP for misclicks.

---

## Product Contract

### Summary

Extend the payment order to carry a **platform** (`linux` | `windows`) chosen before pay. Store it, return it in order status, and require the same value at `GET /api/download`. Serve `binary_path_linux` or `binary_path_windows` accordingly under the existing "3 starts, 24h expiry, 1 success" rules. No new pricing rails; one order = one platform file.

### Problem Frame

Today an order has no platform concept: `POST /api/orders` takes `{wallet_address, chain_id}`, `GET /api/download?token=` defaults to `platform=linux`, and the DB has no platform column. `download.rs` already branches on `?platform=` and `config.rs` already loads `BINARY_PATH_WINDOWS` as `Option<PathBuf>`, but nothing persists the buyer's choice or enforces it. With a Windows binary on the server, the backend must be more than "just an API call": it needs a migration, request/response contract, and a mismatch policy so "pick one at checkout" is real and a wrong download is a clear error rather than a silent wrong file.

### Key Decisions

- **Strict lock: order is bound to chosen platform** — DB stores `platform`, download checks token's order platform equals requested `platform`, mismatch is 409 (or 400) with `platform_mismatch`. (session-settled: user chose strict after tradeoff walkthrough.)
- **Platform chosen before pay** — `POST /api/orders` requires `platform`; frontend sends the toggle value at order creation. (session-settled: user chose before-paying.)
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
  - **Steps:** Lookup by token, check `available` as today, then check `order.platform == requested platform` (normalized lowercase). If mismatch, 409. If `BINDOWS` path is `None`, 503. Else atomic `download_count` claim and stream correct file.
  - **Outcome:** Correct binary streams with correct filename; `download_completed` marks after stream.
  - **Covered by:** R4, R5, R6

- F4. Support correction before success
  - **Trigger:** Buyer reports wrong platform before `download_completed=1`.
  - **Steps:** Operator updates `orders.platform` for that id (and only if not completed).
  - **Outcome:** Buyer can then download the other file with same token.
  - **Covered by:** R7

### Requirements

**Order creation**

- R1. `POST /api/orders` request body gains required `platform: "linux" | "windows"` (case-insensitive, normalized to lowercase `linux`/`windows` at storage). Accept legacy alias `win`/`lin` only if trivial; otherwise strict enum. Unknown value → 400 `{error:"invalid_platform"}`.
- R2. DB `orders` gains column `platform TEXT NOT NULL DEFAULT 'linux'` via migration. New rows store the normalized value; `CreateOrderResponse` includes `platform`. Old rows backfill to `linux`.

**Status and verification**

- R3. `GET /api/orders/{id}` and `POST /api/orders/{id}/submit-tx` success responses include `platform`. Polling re-verify logic is unchanged; `platform` is passthrough.

**Download enforcement**

- R4. `GET /api/download?token=…&platform=…` requires platform that matches the order's `platform` (after normalization). Missing `platform` defaults to the order's platform only for backward compat with old Linux tokens — or defaults to `linux` if order is old. Mismatch → `409 Conflict` (or `400`) with `{error:"platform_mismatch", message:"This order is for windows — you requested linux"}`. Do not consume a download attempt on mismatch.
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

### Outstanding Questions

**Resolve Before Planning**

- None — product decisions above are settled.

**Deferred to Implementation**

- Whether to accept `win`/`lin` alias at `POST /api/orders` (download.rs already does) — keep strict or mirror download alias for tolerance.
- Exact HTTP code for mismatch — 409 Conflict (preferred, matches "locked to platform") vs 400 — decide in planning KTD.

### Sources / Research

- Order lifecycle: `aspera-backend/src/orders.rs` (`CreateOrderRequest`, `Order` struct, `record_order_paid`, `get_order` polling)
- Download handler: `aspera-backend/src/download.rs` (`DownloadQuery.platform` default `linux`, `resolve_product_path`, attempt gating, `CompletionStream`)
- Config: `aspera-backend/src/config.rs` (`binary_path_linux` from `BINARY_PATH_LINUX`/`BINARY_PATH`, `binary_path_windows: Option<PathBuf>` from `BINARY_PATH_WINDOWS`)
- DB: `aspera-backend/migrations/*.sql` (`orders` table, `chain_id`/`token_contract` columns) — next migration adds `platform`
- Infra readiness: Windows exe present as `aspera-backend/aspera-product-win.exe` (~112 MB), reported on AWS.
