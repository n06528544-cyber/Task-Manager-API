# Decision records

Short ADRs: context, decision, alternatives rejected, consequences. Newest
at the bottom with increasing numbers.

## ADR-001 — Native Rust function on Vercel, one axum router

- **Decision:** Deploy as a single Vercel Function (`api/axum.rs`,
  `vercel_runtime` 2.x with the `axum` feature, `VercelLayer`), with a
  catch-all rewrite in `vercel.json`. The same `router(state)` in the library
  crate powers local runs, Docker, and tests.
- **Rejected:** Docker container service (works, but heavier ops and loses
  the "serverless Rust on Vercel" story); one function per route (burns the
  12-function Hobby limit, fragments the pool).
- **Consequences:** Beta runtime — watch release notes; no service bindings;
  filesystem is scratch-only, so Postgres holds all state. Verified against
  the current Vercel guide (Sep–Dec 2026): unique `[[bin]]` per handler,
  release profile with LTO, rewrites select the function while Axum routes
  on the original path.

## ADR-002 — Postgres (Neon/Supabase) with a small pooled connection pool

- **Decision:** sqlx + Postgres through the provider's pooled URL;
  `max_connections` defaults to 5 per instance; pool created once in `main`.
- **Rejected:** SQLite (filesystem is not durable on serverless); a large
  pool (each warm instance multiplies connections against the pooler);
  migrations at startup (slow, racy across instances, needs DDL rights at
  runtime).
- **Consequences:** Migrations are a CI/deploy step (`cargo run --bin
  migrate`, direct URL). Queries must stay cheap — hence indexes matching
  the list query and keyset pagination.

## ADR-003 — Access JWT (15 min) + rotating opaque refresh tokens

- **Decision:** Short-lived HS256 access tokens verified statelessly;
  refresh tokens are 256-bit random values stored as SHA-256 hashes, rotated
  on every use within a family; reuse of a revoked token revokes the family.
- **Rejected:** Long-lived JWTs alone (cannot revoke, theft window too big);
  JWT refresh tokens (same problem, plus claims nobody needs); JWTs in
  cookies for this API (see ADR-005).
- **Consequences:** One DB lookup per refresh/logout only — normal API calls
  stay stateless. Rotation races resolve to "family revoked, log in again",
  which is safe and explainable.

## ADR-004 — Runtime sqlx queries, not `query!` macros

- **Decision:** Use `sqlx::query`/`QueryBuilder` with manually mapped rows.
- **Rejected:** Compile-time-checked `query!` macros. They need a live
  database (or a committed `.sqlx` offline cache generated against one) at
  *build* time — Vercel builds from source, and this project's first build
  happens before any database exists; generating/committing `.sqlx` adds a
  fragile pre-deploy step for a portfolio timeline.
- **Consequences:** SQL mistakes are caught by integration tests against real
  Postgres (CI), not by the compiler. If the team later adopts a
  staging database in the build pipeline, revisiting this ADR with
  `SQLX_OFFLINE=true` + committed `.sqlx` is the natural upgrade.

## ADR-005 — Refresh token in the JSON body, not a cookie

- **Decision:** `POST /auth/refresh` and `/auth/logout` take
  `{ "refresh_token": "…" }` in the body.
- **Rejected:** `HttpOnly` cookie refresh (better against XSS token theft,
  but requires cookie/CORS/CSRF machinery and makes Swagger "try it out"
  flows painful; this API's clients are Swagger UI, curl, and future SPAs
  that can store tokens deliberately).
- **Consequences:** Documented trade-off, not an oversight. The token is
  still high-entropy, hashed at rest, single-use, and expiring — the cookie
  transport can be layered later without changing rotation semantics.

## ADR-006 — Keyset pagination + optimistic locking

- **Decision:** Cursor pagination on `(sort_key, id)`; PATCH requires the
  current `version` and updates `WHERE version = expected`.
- **Rejected:** OFFSET (unstable under inserts, slower deep pages);
  last-write-wins PATCH (lost updates — the exact bug `version` exists to
  prevent; concurrency test proves one-writer-wins).
- **Consequences:** Clients must round-trip `next_cursor` and `version`;
  both are in the OpenAPI examples so the flows are discoverable in
  `/docs`.

## ADR-007 — Rate limiting in Postgres

- **Decision:** Fixed-window counters in a `rate_limits` table, incremented
  by one atomic upsert per login/register attempt.
- **Rejected:** In-memory/tower counters (per-instance, useless across
  serverless instances — an attacker just waits for a cold instance);
  external Redis (extra service for a two-endpoint limit).
- **Consequences:** One indexed upsert per auth attempt; old windows are
  inert rows (pruning is a one-line ops job, noted in the migration).

## ADR-008 — Degraded router when misconfigured

- **Decision:** The Vercel entry point catches config/pool failures at cold
  start and serves `/health` + `/docs` + envelope-shaped 503s for the API.
- **Rejected:** Crashing the function (every route 500s identically; "bad
  env vars" and "broken code" look the same in logs and smoke tests).
- **Consequences:** Deployment smoke tests can distinguish config problems
  from code problems. The instance recovers on its next cold start once env
  vars are fixed; local/test paths still fail fast as usual.

## ADR-009 — No sqlx `macros` feature; migrations loaded at runtime

- **Decision:** Depend on sqlx with `default-features = false` (Postgres
  features only) and load migrations with `Migrator::new("migrations")`
  instead of the `sqlx::migrate!()` macro.
- **Rejected:** Keeping sqlx's default features / the `macros` feature.
  They drag `sqlx-mysql` and `sqlx-sqlite` into a Postgres-only dependency
  tree, which RustSec flags (`rsa 0.9.10` RUSTSEC-2023-0071,
  `libsqlite3-sys 0.30.1` RUSTSEC-2026-0459) — failing `cargo audit` for
  drivers this app never runs. Also rejected: `.cargo/audit.toml` ignores
  (silencing the signal instead of removing the dead dependencies).
- **Consequences:** The `migrations/` directory must sit in the binary's
  working directory (repo root locally and in CI, `/app` in Docker — the
  image already copies it there). We lose compile-time embedding of
  migration files; CI's migrate step catches a bad path immediately.

## ADR-010 — Depend on sqlx-core + sqlx-postgres directly, not the umbrella

- **Decision:** Drop the `sqlx` umbrella crate; depend on `sqlx-core` and
  `sqlx-postgres` directly (the umbrella only re-exported them plus weak
  feature forwards). Supersedes the dependency half of ADR-009.
- **Context:** Even with `default-features = false` and Postgres-only
  features, a fresh `Cargo.lock` still contained `sqlx-mysql`,
  `sqlx-sqlite`, `sqlx-macros` and their vulnerable transitive deps
  (`rsa 0.9.10`, `libsqlite3-sys 0.30.1`), failing `cargo audit`.
  `cargo tree --target all` (plain and feature edges) proved them
  unreachable for every target, and the enabled feature list on `sqlx`
  was exactly Postgres-only — Cargo records the umbrella's weak
  forwards (`dep?/feature`) in the lock graph regardless.
- **Rejected:** `.cargo/audit.toml` ignores (leaves vulnerable crates in
  the lock and risks masking future findings); sqlx 0.9 upgrade (same
  weak-forward structure, likely same lock ghosts, plus major-version
  churn); hand-pruning `Cargo.lock` (Cargo regenerates it).
- **Consequences:** Imports name `sqlx_core`/`sqlx_postgres` directly.
  `cargo audit` now scans a lock with no driver ghosts. If a future
  feature needs umbrella-only surface (e.g. `query!` macros), revisit.
