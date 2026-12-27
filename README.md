# taskforge-api

A portfolio-grade REST API in Rust: users sign up, log in, and manage their
own tasks — with Argon2id password hashing, short-lived JWTs, rotating
refresh tokens with reuse detection, cursor pagination, optimistic locking,
and OpenAPI docs you can try in the browser.

![CI](https://github.com/n06528544-cyber/Task-Manager-API/actions/workflows/ci.yml/badge.svg)

- **Live docs:** _add the Vercel URL here after deploying (see below) — then
  a recruiter can register and create a task within two minutes._
- **Stack:** Rust (stable, edition 2024) · axum 0.8 · tokio · sqlx +
  PostgreSQL (Neon/Supabase) · serde + validator · jsonwebtoken · argon2 ·
  utoipa + Swagger UI · tracing · thiserror · tower-http · Vercel Rust
  runtime (`vercel_runtime` 2.x)

## Try it (once deployed)

1. Open `/docs`, click **Authorize**, and paste nothing yet.
2. `POST /api/v1/auth/register` with an email + password → copy
   `access_token` into **Authorize**.
3. `POST /api/v1/tasks` with `{ "title": "Ship it" }`.
4. `GET /api/v1/tasks`, then PATCH it back with its `"version": 1`.

## Run locally

### Option A — Docker Compose (fastest)

```bash
cp .env.example .env        # only if you also run the binary natively
docker compose up --build
curl http://localhost:8080/health
curl http://localhost:8080/docs   # Swagger UI
```

Compose starts Postgres 16 and the API; the local binary applies migrations
at startup because `RUN_MIGRATIONS=true` *in compose only*.

### Option B — Native (Rust + your own Postgres)

```bash
rustup default stable
cp .env.example .env        # then set DATABASE_URL and JWT_SECRET for real
cargo run --bin migrate     # apply migrations (direct URL)
cargo run --bin local       # http://localhost:8080
```

### Smoke test with curl

```bash
API=http://localhost:8080/api/v1

# Register (201) — save access_token and refresh_token from the response.
curl -s -X POST $API/auth/register -H 'content-type: application/json' \
  -d '{"email":"ada@example.com","password":"correct horse battery"}'

# Create a task (201)
curl -s -X POST $API/tasks -H "authorization: Bearer $ACCESS_TOKEN" \
  -H 'content-type: application/json' -d '{"title":"Write the README"}'

# List with cursor pagination (limit 1..100, default 20)
curl -s "$API/tasks?limit=2&status=todo&sort=created_at_desc" \
  -H "authorization: Bearer $ACCESS_TOKEN"

# Update — must send the task's current "version" (409 if stale)
curl -s -X PATCH $API/tasks/$TASK_ID -H "authorization: Bearer $ACCESS_TOKEN" \
  -H 'content-type: application/json' \
  -d '{"status":"in_progress","version":1}'

# Rotate refresh token; reusing the old one revokes the whole family (401)
curl -s -X POST $API/auth/refresh -H 'content-type: application/json' \
  -d "{\"refresh_token\":\"$REFRESH_TOKEN\"}"
```

## API at a glance

| Method | Path | Auth | Notes |
|---|---|---|---|
| POST | `/api/v1/auth/register` | – | 201; 409 duplicate email; 429 rate-limited |
| POST | `/api/v1/auth/login` | – | 401 generic on bad credentials |
| POST | `/api/v1/auth/refresh` | – | rotation + reuse detection |
| POST | `/api/v1/auth/logout` | – | revokes the refresh token |
| GET | `/api/v1/me` | Bearer | current user |
| GET | `/api/v1/tasks` | Bearer | filters `status`, `priority`; sorts; cursor pagination |
| POST | `/api/v1/tasks` | Bearer | 201 |
| GET/PATCH/DELETE | `/api/v1/tasks/{id}` | Bearer | another user's task → 404; PATCH needs `version` → 409 when stale |
| GET | `/health` `/ready` `/docs` `/openapi.json` (outside prefix) | – | probes + docs |

All errors share one envelope:
`{ "error": { "code", "message", "details", "request_id" } }` — see
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the full contract,
threat model, and diagrams, and [docs/DECISIONS.md](docs/DECISIONS.md) for
the why behind each choice.

## Configuration

| Variable | Required | Default | Notes |
|---|---|---|---|
| `DATABASE_URL` | yes | – | **Pooled** URL for the app; direct URL for the `migrate` binary/CI |
| `JWT_SECRET` | yes | – | ≥ 32 chars; `openssl rand -hex 32` |
| `CORS_ALLOWED_ORIGINS` | no | localhost:3000,5173 | exact origins, no wildcard |
| `ACCESS_TOKEN_TTL_SECS` | no | 900 | 15 minutes |
| `REFRESH_TOKEN_TTL_SECS` | no | 2592000 | 30 days |
| `LOGIN_RATE_LIMIT` / `REGISTER_RATE_LIMIT` | no | 10 / 5 | per `RATE_LIMIT_WINDOW_SECS` (60) |
| `MAX_BODY_BYTES` / `REQUEST_TIMEOUT_SECS` | no | 65536 / 30 | request guardrails |
| `DATABASE_POOL_MAX_CONNECTIONS` | no | 5 | keep small on serverless |
| `RUN_MIGRATIONS` | no | false | local binary only; never on Vercel |

Secrets go in `.env` locally (git-ignored), in Vercel/GitHub settings when
deployed — never in this repo.

## Tests

```bash
DATABASE_URL=postgres://taskforge@…/taskforge_test cargo test
```

Integration tests run against a real Postgres (Testcontainers/service
containers in CI; migrations applied by the test harness). They cover the
auth flow, invalid input, unauthorized access, cross-user isolation
(404), pagination edges, stale/concurrency version conflicts, refresh-token
reuse revoking the family, logout, and the 429 rate limit.

CI (`.github/workflows/ci.yml`) runs `cargo fmt --check`,
`cargo clippy -- -D warnings`, migrations, the test suite against a
Postgres 16 service, and a RustSec dependency audit.

## Deploy on Vercel

The runtime is Vercel's native Rust runtime (Beta). One function
(`api/axum.rs`) behind a catch-all rewrite serves the whole router.

1. **Database (once):** create a free Postgres database (e.g. Neon).
   Keep two URLs: the **pooled** URL (app runtime) and the **direct** URL
   (migrations). *Never paste either into chat or git.*
2. **Migrate:** run `DATABASE_URL=<direct-url> cargo run --bin migrate`
   locally once, or let the CI pipeline's migrate step handle test DBs —
   production migrations are run by you/CI with the direct URL, never at
   function startup.
3. **Vercel project:** import this repository at
   [vercel.com/new](https://vercel.com/new). No framework/build/output
   settings are needed — Vercel detects `api/*.rs` + `Cargo.toml`
   (`[[bin]]` per handler) and builds via `vercel_runtime`. Production
   deploys come from `main`; expect a preview deployment per branch.
4. **Environment variables (Production and Preview separately):** in
   Project → Settings → Environment Variables add `DATABASE_URL` (pooled —
   a *separate database branch* for Preview) and `JWT_SECRET` (≥32 random
   characters). Add `CORS_ALLOWED_ORIGINS` if a browser origin other than
   localhost will call the API.
5. **Smoke test:** open `https://<your-deployment>/docs` and run through
   register → create task → list. `/health` should return
   `{"status":"ok"}` even before step 4 is finished (the function serves a
   degraded docs/health router while misconfigured, and API calls return
   `503 service_unavailable` until the env vars are right).
6. **Preview databases:** give Preview its own database branch + pooled URL
   so preview code never touches production data.

## Project notes

- `docs/PROGRESS.md` — done / next / open problems (read first in a new chat).
- `docs/INTERVIEW.md` — likely questions about this code, with answers.
- Resume bullets (use once true — live URL + green CI):

  > Built and deployed a REST API in Rust (axum, sqlx, PostgreSQL) on
  > Vercel, with OpenAPI documentation. · Implemented Argon2id password
  > hashing, short-lived JWTs and rotating refresh tokens with reuse
  > detection. · Added integration tests and a CI pipeline covering
  > authorization, validation and concurrent updates.

## License

MIT
