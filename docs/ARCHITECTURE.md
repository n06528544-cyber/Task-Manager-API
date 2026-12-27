# Architecture

## Diagram

```mermaid
flowchart LR
    Client[Browser / curl / recruiter]
    subgraph Vercel["Vercel project"]
        RW[Rewrite /(.*) -> /api/axum]
        FN["One Rust function<br/>api/axum.rs (vercel_runtime 2.x, axum feature)"]
        RT["axum router — src/lib.rs<br/>request_id → CORS → trace → body limit → timeout"]
        H[handlers<br/>routes/]
        S[services<br/>business rules]
        R[repositories<br/>all SQL]
        RW --> FN --> RT --> H --> S --> R
    end
    R --> PG[("PostgreSQL<br/>pooled URL, small per-instance pool")]
    CI["GitHub Actions CI<br/>migrate binary + tests (direct URL)"] --> PG
    RT --> DOC["GET /docs (Swagger UI)<br/>GET /openapi.json"]
```

Request flow for a protected endpoint:

1. The Vercel rewrite sends every path to the single `axum` function; Axum
   still routes on the original path.
2. Middleware assigns/echoes `x-request-id`, applies the CORS allowlist,
   tracing, a 64 KiB body limit, and a 30 s timeout.
3. The `AuthUser` extractor verifies the HS256 access JWT statelessly
   (signature + expiry, 15-minute lifetime).
4. The handler validates the DTO, the service applies business rules, and
   the repository runs parameterized SQL — always filtered by `user_id`.

## Folder tree

```
api/axum.rs            Vercel entry point; only wires things up
src/
  lib.rs               build_app / router(state) / degraded_router / middleware
  bin/local.rs         normal HTTP server (local + Docker)
  bin/migrate.rs       applies migrations (CI / deploys, direct URL)
  config.rs            typed env config, fail-fast
  error.rs             AppError → the one HTTP error envelope
  auth/                Argon2id, JWT, refresh-token helpers, AuthUser extractor
  routes/              auth, tasks, health handlers (+ OpenAPI ApiDoc)
  services/            business rules (rotation/reuse, locking, pagination)
  repositories/        all SQL (users, refresh_tokens, tasks, rate_limits)
  models/              DTOs and database rows
migrations/            SQL migrations (sqlx)
tests/                 integration tests against real Postgres
docs/                  this file, DECISIONS.md, PROGRESS.md, INTERVIEW.md
.github/workflows/     CI: fmt, clippy -D warnings, tests, audit
Dockerfile, docker-compose.yml   local development
vercel.json, Cargo.toml, .env.example, README.md
```

## Data model

| Table | Columns | Notes |
|---|---|---|
| `users` | `id uuid PK`, `email text`, `password_hash text`, `created_at timestamptz` | Unique index on `lower(email)` → case-insensitive uniqueness in the database, not only in app code. |
| `refresh_tokens` | `id`, `user_id FK→users`, `token_hash unique`, `family_id`, `expires_at`, `revoked_at`, `created_at` | Only SHA-256 hashes stored. Rotation revokes the presented token and inserts a successor in the same family; reuse revokes the family. |
| `tasks` | `id`, `user_id FK`, `title`, `description`, `status` (`todo\|in_progress\|done`), `priority` (`low\|medium\|high`), `due_at`, `version int ≥1`, timestamps | CHECK constraints mirror the Rust enums. Indexes: `(user_id, created_at DESC, id)`, `(user_id, status)`, `(user_id, due_at)`. |
| `rate_limits` | `(key, window_start) PK`, `count` | Postgres fixed-window counters — shared across serverless instances, unlike memory. |

## API contract

Prefix `/api/v1`; system routes live outside it.

| Method | Path | Auth | Success | Notable errors |
|---|---|---|---|---|
| POST | `/auth/register` | – | 201 tokens | 409 `email_taken`, 422, 429 |
| POST | `/auth/login` | – | 200 tokens | 401 `invalid_credentials`, 429 |
| POST | `/auth/refresh` | – | 200 rotated tokens | 401 `invalid_token` / `token_reuse_detected` |
| POST | `/auth/logout` | – | 204 | 422 |
| GET | `/me` | Bearer | 200 user | 401 |
| GET | `/tasks` | Bearer | 200 `{items, next_cursor}` | 422 bad filter/limit/cursor |
| POST | `/tasks` | Bearer | 201 task | 422 |
| GET | `/tasks/{id}` | Bearer | 200 task | 404 (incl. another user's) |
| PATCH | `/tasks/{id}` | Bearer | 200 task, `version+1` | 404, 409 `conflict`, 422 |
| DELETE | `/tasks/{id}` | Bearer | 204 | 404 |
| GET | `/health`, `/ready`, `/docs`, `/openapi.json` | – | 200 / 503 for ready | – |

Every error uses one envelope, including unknown routes:

```json
{ "error": { "code": "validation_error", "message": "validation failed",
  "details": { "email": ["must be a valid email address"] },
  "request_id": "8d4f…" } }
```

### Pagination

`GET /tasks` uses keyset (cursor) pagination, not OFFSET: the cursor encodes
the last row's sort key + id as base64url JSON, so pages stay stable under
concurrent inserts. `limit` is 1–100 (default 20); the server fetches
`limit + 1` rows to decide whether `next_cursor` exists. Sorts:
`created_at_desc` (default), `created_at_asc`, `due_at_asc`, `due_at_desc`
(a cursor issued for one sort is rejected for another). Filters: `status`,
`priority`.

### Optimistic locking

`PATCH` requires the task's current `version`. The update is
`… WHERE id AND user_id AND version = $expected`; Postgres serializes
concurrent writers on the row lock, so exactly one wins and the loser gets
`409` with `details.current_version`. `description: null` / `due_at: null`
clear those fields; omitting them leaves them unchanged.

## Security / threat model

| Threat | Mitigation |
|---|---|
| Credential stuffing / brute force | Argon2id hashing (never store plaintext); Postgres rate limits on register (5/min/IP) and login (10/min/IP+email); generic `invalid_credentials` for unknown email *and* wrong password; dummy-hash verification to blunt timing oracles. |
| Token theft | Access JWTs live 15 min and are stateless; refresh tokens are 256-bit random, stored only as SHA-256 hashes, rotated on every use; presenting a revoked token revokes its whole family. |
| IDOR (another user's task) | Every task query filters by `user_id`; misses are `404`, never `403`, so existence is not leaked. |
| SQL injection | Parameterized queries everywhere; the paginated list is built with `QueryBuilder` binds and a whitelisted sort match — user input never becomes SQL text. |
| Mass assignment | Request DTOs use `deny_unknown_fields`. |
| Oversized/abusive bodies | 64 KiB body-limit middleware; per-field length caps; 30 s request timeout. |
| Cross-origin abuse | CORS is an exact-origin allowlist from env (wildcards rejected at config load); no credentialed CORS (Bearer tokens, not cookies). |
| Error.detail leakage | One error type; 5xx bodies are always generic, causes go to server logs only. Secrets live in env vars — never in code, logs, or git (`.env.example` has fakes only). |
| User enumeration via register | Duplicate email returns `409 email_taken` (a deliberate, documented trade-off for a portfolio API; login does not enumerate). |

## Serverless rules (Vercel Rust runtime, Beta)

- The function filesystem is read-only except `/tmp` — all state is in
  Postgres. No SQLite, no local files.
- One function (`api/axum.rs`) behind a catch-all rewrite keeps us inside
  the Hobby function-count limit and gives pool/middleware one home.
- The pool is created once per instance in `main` with a small
  `max_connections` (default 5) against the pooled database URL.
- Migrations run from CI / the `migrate` binary with a **direct** URL —
  never at function startup — and are written to be backward compatible.
- Preview deployments should use a separate database branch (Neon branch /
  Supabase branch) with its own pooled URL in the Preview environment.
- If env/DB config is broken at cold start, the function serves a degraded
  router (`/health`, `/docs`, `/openapi.json` work; API routes return
  `503 service_unavailable`) instead of crashing every route.
