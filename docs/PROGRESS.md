# Progress

> Read this first in a new chat, then continue from "Next".

## Done

- [x] Requirements + research: Vercel Rust runtime guide (`vercel_runtime`
      2.x, `axum` feature, `VercelLayer`, catch-all rewrite), axum 0.8 /
      sqlx / utoipa-swagger-ui current APIs checked against official docs.
- [x] Design: `docs/ARCHITECTURE.md` (diagram, data model, API contract,
      threat model) and `docs/DECISIONS.md` (ADR-001…010).
- [x] Full implementation on branch `arena/a64174e4-task-manager-api`:
      auth (Argon2id, 15-min JWTs, rotating refresh tokens with reuse
      detection), tasks CRUD with ownership scoping, cursor pagination,
      optimistic locking (409), Postgres rate limiting, error envelope,
      middleware (request-id, CORS, trace, body limit, timeout), OpenAPI +
      Swagger UI at `/docs`.
- [x] Migrations, `migrate` binary (CI runs it with a direct URL; never at
      function startup), Docker/docker-compose for local runs, Vercel
      config, degraded-router fallback for misconfigured cold starts.
- [x] Tests: unit tests (config, errors, auth, cursor, models) and
      integration tests against real Postgres (auth flow, invalid input,
      unauthorized, cross-user 404, pagination edges, version conflicts
      incl. concurrent patches, refresh reuse → family revoke, logout,
      rate limit 429, envelope/request-id, health/docs).
- [x] CI green on this branch (first full green run 2026-12-27):
      `cargo fmt --check`, `cargo clippy -- -D warnings`, migrations,
      `cargo test` with a Postgres 16 service, RustSec audit — all pass.
- [x] Bring-up fixes along the way: zero JWT leeway (jsonwebtoken defaults
      to 60s), INT4→i64 decode fix in rate limiting (`CAST … AS BIGINT`),
      runtime-loaded migrations (ADR-009), and dropping the `sqlx`
      umbrella crate for `sqlx-core` + `sqlx-postgres` direct deps so its
      weak forwards stop dragging MySQL/SQLite drivers (and two RustSec
      advisories) into `Cargo.lock` (ADR-010).
- [x] Temporary CI bootstrap (bot commits of fmt + lockfile during
      bring-up) removed now that the tree is formatted and locked from
      maintainer commits; workflow token is `contents: read` again.

## Next

1. Merge this branch via PR to `main`.
2. Deploy:
   - create the Vercel project from the repo (production from `main`);
   - set `DATABASE_URL` (pooled) and `JWT_SECRET` (≥32 random chars) in
     Vercel env settings — never in chat/git;
   - run `cargo run --bin migrate` (or CI) against the direct URL;
   - smoke test `/health`, `/docs`, register → create task on the live URL;
   - use a separate database branch + env values for Preview.
3. Update the README live URL once deployed, then use the resume bullets.

## Open problems / not verified yet

- The build sandbox has no Rust/Docker/Postgres, so GitHub Actions is the
  compiler/tester of record (all green, see above). Locally, run
  `docker compose up` per the README.
- Live Vercel deploy pending user-provided database + env vars (see README
  "Deploy on Vercel" click-by-click). No secrets were shared in chat or code.
- `cargo audit` warnings (not failures): `chrono` and `proc-macro-error2`
  are flagged unmaintained upstream; no fixed upgrade exists yet.
- `rate_limits` rows for old windows accumulate; prune with the SQL noted
  in the initial migration when volume matters.
