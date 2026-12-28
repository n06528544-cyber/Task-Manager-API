# TaskForge API

![CI](https://github.com/n06528544-cyber/Task-Manager-API/actions/workflows/ci.yml/badge.svg)

A production-style REST API for personal task management, built in **Rust**
with axum and PostgreSQL and deployed as a single serverless function on
Vercel. Users register and log in, then create, list, update, and delete
their own tasks — with cursor pagination, optimistic locking, and OpenAPI
documentation you can try directly in the browser at `/docs`.

- **Live API:** _pending deployment — see [Deployment](#deployment-vercel--postgres) below_
- **Interactive docs:** `/docs` (Swagger UI) · `/openapi.json`
- **Design docs:** [Architecture](docs/ARCHITECTURE.md) ·
  [Decisions (ADRs)](docs/DECISIONS.md) · [Interview notes](docs/INTERVIEW.md)

## Contents

- [Features](#features)
- [Architecture](#architecture)
- [Tech stack](#tech-stack)
- [Quickstart](#quickstart)
- [Usage examples](#usage-examples)
- [API reference](#api-reference)
- [Configuration](#configuration)
- [Testing and CI](#testing-and-ci)
- [Deployment (Vercel + Postgres)](#deployment-vercel--postgres)
- [Project structure](#project-structure)
- [License](#license)

## Features

**Authentication & security**

- Argon2id password hashing; passwords are never stored or logged in plaintext
- Short-lived HS256 access tokens (15 min) + rotating opaque refresh tokens
  (30 days, stored only as SHA-256 hashes) with **reuse detection** — presenting
  an already-rotated token revokes its whole token family
- Postgres-backed fixed-window **rate limiting** on login and register
- Generic login errors and dummy-hash verification to resist user enumeration
  and timing attacks
- Strict CORS allowlist (exact origins, wildcards rejected at startup),
  `deny_unknown_fields` request DTOs, 64 KiB body limit, 30 s request timeout
- One consistent error envelope for every failure, with `x-request-id`
  correlation; 5xx responses never leak internal details to clients

**Tasks**

- Full CRUD, strictly scoped to the owning user (another user's task is `404`)
- Filters by `status` and `priority`; four sort orders
- **Keyset (cursor) pagination** — stable pages under concurrent writes
- **Optimistic locking** on updates: stale `version` → `409 Conflict`
  with the current version in the error details
- Database-level integrity: unique case-insensitive emails, CHECK constraints
  mirroring the API enums, foreign keys with cascade deletes

**Platform**

- Single Vercel Rust function behind a catch-all rewrite; the same router
  runs locally, in Docker, and in tests
- Fail-fast typed configuration — the app refuses to start misconfigured,
  and on Vercel serves a degraded health/docs router instead of crashing
- Runtime-loaded SQL migrations (no compile-time database needed to build)
- Full test suite (unit + integration) and a CI pipeline with fmt, clippy
  with warnings denied, migration checks, tests, and a RustSec audit

## Architecture

```mermaid
flowchart LR
    Client[Browser / curl]
    subgraph Vercel["Vercel"]
        RW["Rewrite /(.*) → /api/axum"]
        FN["Rust function<br/>api/axum.rs<br/>(vercel_runtime 2.x)"]
        RT["axum router — src/lib.rs<br/>request-id · CORS · trace<br/>body limit · timeout"]
        H["routes/<br/>HTTP handlers"]
        S["services/<br/>business rules"]
        R["repositories/<br/>all SQL"]
        RW --> FN --> RT --> H --> S --> R
    end
    R --> PG[("PostgreSQL<br/>pooled connection")]
    RT --> DOC["/docs · /openapi.json"]
    CI["GitHub Actions CI<br/>migrate + tests"] --> PG
```

**Request flow** (protected endpoint):

1. The Vercel rewrite sends every path to the single Rust function; axum
   still routes on the original path.
2. Middleware assigns/echoes `x-request-id`, applies the CORS allowlist,
   tracing, the body-size limit, and the timeout.
3. The `AuthUser` extractor verifies the HS256 access token statelessly
   (signature + expiry).
4. The handler validates the DTO → the service applies business rules →
   the repository runs parameterized SQL, always filtered by `user_id`.

**Layer responsibilities**

| Layer | Responsibility |
|---|---|
| `routes/` | HTTP concerns only: status codes, DTOs, OpenAPI annotations |
| `services/` | Business rules: token rotation/reuse, optimistic locking, pagination policy, rate limiting |
| `repositories/` | All SQL in one place; every query is ownership-scoped |
| `models/` | Request/response DTOs and database row types |
| `auth/` | Hashing, JWT issue/verify, refresh-token generation, `AuthUser` extractor |

**Serverless rules that shape the design**

- No state on the function filesystem — everything lives in Postgres
  (including rate-limit counters, so limits work across instances).
- One small connection pool per function instance (default 5) against a
  **pooled** database URL; migrations run from CI / the `migrate` binary
  with a **direct** URL — never at function startup.
- If env/DB configuration is broken at cold start, the function serves a
  degraded router (`/health`, `/docs`, `/openapi.json` still work; API
  routes return `503`) instead of failing every route.

Full details — data model, API contract, and threat model — are in
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md); the reasoning behind each
major choice is recorded as ADRs in [docs/DECISIONS.md](docs/DECISIONS.md).

## Tech stack

| Concern | Choice |
|---|---|
| Language / runtime | Rust (stable, edition 2024) · tokio |
| HTTP | axum 0.8 · tower-http (CORS, trace, timeout) |
| Database | PostgreSQL via sqlx 0.8 (`sqlx-core` + `sqlx-postgres` direct deps, runtime queries — see ADR-010) |
| Auth | `argon2` (Argon2id) · `jsonwebtoken` 12 (HS256, rust_crypto) · `sha2` for refresh-token hashing |
| Validation | `validator` derive + `deny_unknown_fields` DTOs |
| API docs | `utoipa` + Swagger UI at `/docs` |
| Errors / logging | `thiserror` typed errors · `tracing` structured logs |
| Hosting | Vercel Rust runtime (`vercel_runtime` 2.x); Docker for local dev |
| CI | GitHub Actions: fmt, clippy (`-D warnings`), migrations, tests, `cargo audit` |

## Quickstart

### Option A — Docker Compose (recommended)

```bash
cp .env.example .env     # set a real JWT_SECRET (≥ 32 characters)
docker compose up --build
curl http://localhost:8080/health
# Swagger UI: http://localhost:8080/docs
```

Compose starts PostgreSQL 16 and the API. The local binary applies
migrations at startup because `RUN_MIGRATIONS=true` is set **in Compose
only** — never enable it on Vercel.

### Option B — Native (Rust + your own Postgres)

```bash
rustup default stable
cp .env.example .env     # set DATABASE_URL and JWT_SECRET
cargo run --bin migrate  # apply migrations (direct URL)
cargo run --bin local    # http://localhost:8080
```

Generate a JWT secret with `openssl rand -hex 32`.

## Usage examples

```bash
API=http://localhost:8080/api/v1

# Register — 201 with access_token + refresh_token
curl -s -X POST $API/auth/register -H 'content-type: application/json' \
  -d '{"email":"ada@example.com","password":"correct horse battery"}'

# Create a task — 201
curl -s -X POST $API/tasks -H "authorization: Bearer $ACCESS_TOKEN" \
  -H 'content-type: application/json' -d '{"title":"Write the README"}'

# List tasks — cursor pagination (limit 1–100, default 20)
curl -s "$API/tasks?limit=2&status=todo&sort=created_at_desc" \
  -H "authorization: Bearer $ACCESS_TOKEN"

# Update a task — must send its current "version" (409 if stale)
curl -s -X PATCH $API/tasks/$TASK_ID -H "authorization: Bearer $ACCESS_TOKEN" \
  -H 'content-type: application/json' \
  -d '{"status":"in_progress","version":1}'

# Rotate the refresh token — reusing the old one revokes the whole family (401)
curl -s -X POST $API/auth/refresh -H 'content-type: application/json' \
  -d "{\"refresh_token\":\"$REFRESH_TOKEN\"}"
```

In Swagger UI at `/docs`: call register, copy `access_token` into
**Authorize**, then try the task endpoints.

## API reference

Prefix `/api/v1`; system routes live outside it.

| Method | Path | Auth | Success | Notable errors |
|---|---|---|---|---|
| POST | `/api/v1/auth/register` | – | 201 tokens | 409 `email_taken` · 422 · 429 |
| POST | `/api/v1/auth/login` | – | 200 tokens | 401 `invalid_credentials` · 429 |
| POST | `/api/v1/auth/refresh` | – | 200 rotated tokens | 401 `invalid_token` / `token_reuse_detected` |
| POST | `/api/v1/auth/logout` | – | 204 | 422 |
| GET | `/api/v1/me` | Bearer | 200 user | 401 |
| GET | `/api/v1/tasks` | Bearer | 200 `{items, next_cursor}` | 422 bad filter/limit/cursor |
| POST | `/api/v1/tasks` | Bearer | 201 task | 422 |
| GET | `/api/v1/tasks/{id}` | Bearer | 200 task | 404 (incl. another user's task) |
| PATCH | `/api/v1/tasks/{id}` | Bearer | 200 task, `version + 1` | 404 · 409 `conflict` · 422 |
| DELETE | `/api/v1/tasks/{id}` | Bearer | 204 | 404 |
| GET | `/health` `/ready` `/docs` `/openapi.json` | – | 200 (`/ready` → 503 if DB unreachable) | – |

**Pagination:** keyset cursors encode the last row's sort key + id
(base64url JSON); a cursor issued for one sort is rejected (422) for
another. Sorts: `created_at_desc` (default), `created_at_asc`,
`due_at_asc`, `due_at_desc`. Filters: `status`, `priority`.

**Optimistic locking:** `PATCH` requires the task's current `version`;
the losing writer gets `409` with `details.current_version`. Send
`"description": null` / `"due_at": null` to clear a field; omit to keep it.

**Errors** — one envelope everywhere, including unknown routes:

```json
{
  "error": {
    "code": "validation_error",
    "message": "validation failed",
    "details": { "email": ["must be a valid email address"] },
    "request_id": "8d4f…"
  }
}
```

## Configuration

Fail-fast: invalid values abort startup with a clear message. Secrets live
in `.env` locally (git-ignored) and in hosting-platform settings when
deployed — never in this repository.

| Variable | Required | Default | Notes |
|---|---|---|---|
| `DATABASE_URL` | yes | – | **Pooled** URL for the app; **direct** URL for `migrate`/CI |
| `JWT_SECRET` | yes | – | ≥ 32 chars; `openssl rand -hex 32` |
| `CORS_ALLOWED_ORIGINS` | no | `localhost:3000,5173` | exact origins, no wildcard |
| `ACCESS_TOKEN_TTL_SECS` | no | `900` | 15 minutes |
| `REFRESH_TOKEN_TTL_SECS` | no | `2592000` | 30 days |
| `LOGIN_RATE_LIMIT` / `REGISTER_RATE_LIMIT` | no | `10` / `5` | per `RATE_LIMIT_WINDOW_SECS` (60) |
| `MAX_BODY_BYTES` / `REQUEST_TIMEOUT_SECS` | no | `65536` / `30` | request guardrails |
| `DATABASE_POOL_MAX_CONNECTIONS` | no | `5` | keep small on serverless |
| `RUN_MIGRATIONS` | no | `false` | local binary only — never on Vercel |
| `PORT` | no | `8080` | local binary |
| `RUST_LOG` | no | `info` | tracing filter |

## Testing and CI

```bash
DATABASE_URL=postgres://taskforge@localhost:5432/taskforge_test cargo test
```

- **Unit tests** — config validation, error mapping, auth primitives,
  cursor encode/decode, model validation.
- **Integration tests** (`tests/api_integration.rs`) — run against a real
  Postgres (the harness applies migrations itself): auth flow, invalid
  input, unauthorized access, cross-user isolation (404), pagination
  edges, stale/concurrent version conflicts, refresh-token reuse revoking
  the family, logout, rate-limit 429, and the error envelope.
- **CI** (`.github/workflows/ci.yml`, Postgres 16 service): `cargo fmt
  --check` → `clippy -D warnings` → migrations → `cargo test` →
  RustSec `cargo audit` on the committed lockfile. All green on `main`.

## Deployment (Vercel + Postgres)

1. **Database (once):** create a free Postgres database (e.g. Neon or
   Supabase) and keep two URLs: the **pooled** URL (app runtime) and the
   **direct** URL (migrations). Never paste either into chat or git.
2. **Migrate:** `DATABASE_URL=<direct-url> cargo run --bin migrate` once.
   Migrations never run at function startup.
3. **Vercel project:** import this repo at
   [vercel.com/new](https://vercel.com/new). No framework/build settings
   are needed — Vercel detects `api/*.rs` + `Cargo.toml` and builds via
   `vercel_runtime`. Production deploys come from `main`; each branch gets
   a preview deployment.
4. **Environment variables:** in Project → Settings → Environment
   Variables, add `DATABASE_URL` (pooled) and `JWT_SECRET` (≥ 32 random
   characters) for Production — and a **separate database branch** URL for
   Preview, so preview code never touches production data.
5. **Smoke test:** open `https://<your-deployment>/docs` and run
   register → create task → list. `/health` returns `{"status":"ok"}`
   even before step 4 is finished (degraded mode, above).

## Project structure

```
api/axum.rs              Vercel entry point (wiring only)
src/
  lib.rs                 router, middleware, degraded router
  bin/local.rs           HTTP server (local + Docker)
  bin/migrate.rs         applies migrations (CI / deploys)
  config.rs              typed env config, fail-fast
  error.rs               AppError → the one HTTP error envelope
  auth/                  Argon2id, JWT, refresh tokens, AuthUser extractor
  routes/                auth, tasks, health handlers (+ OpenAPI types)
  services/              business rules (rotation, locking, pagination)
  repositories/          all SQL (users, refresh_tokens, tasks, rate_limits)
  models/                DTOs and database rows
migrations/              SQL migrations
tests/                   integration tests against real Postgres
docs/                    ARCHITECTURE · DECISIONS (ADRs) · INTERVIEW · PROGRESS
.github/workflows/ci.yml fmt · clippy · migrate · test · audit
Dockerfile, docker-compose.yml, vercel.json   deployment configs
```

## Documentation

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — diagram, data model, API
  contract, threat model, serverless rules
- [docs/DECISIONS.md](docs/DECISIONS.md) — ADRs 001–010 (why sqlx runtime
  queries, why no umbrella crate, why Postgres rate limits, …)
- [docs/INTERVIEW.md](docs/INTERVIEW.md) — likely interview questions about
  this codebase, with answers
- [docs/PROGRESS.md](docs/PROGRESS.md) — project status and next steps

## License

MIT
