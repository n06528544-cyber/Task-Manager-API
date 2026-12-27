# Progress

> Read this first in a new chat, then continue from "Next".

## Done

- [x] Requirements + research: Vercel Rust runtime guide (`vercel_runtime`
      2.x, `axum` feature, `VercelLayer`, catch-all rewrite), axum 0.8 /
      sqlx / utoipa-swagger-ui current APIs checked against official docs.
- [x] Design: `docs/ARCHITECTURE.md` (diagram, data model, API contract,
      threat model) and `docs/DECISIONS.md` (ADR-001…008).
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
- [x] CI workflow: `cargo fmt --check`, `cargo clippy -- -D warnings`,
      migrations, `cargo test` with a Postgres 16 service, RustSec audit.

## Next

1. Confirm the GitHub Actions run for this branch is green (fmt/clippy/test/audit).
2. Commit the generated `Cargo.lock` (downloaded from the CI artifact).
3. Merge the branch via PR, then deploy:
   - create the Vercel project from the repo (production from `main`);
   - set `DATABASE_URL` (pooled) and `JWT_SECRET` (≥32 random chars) in
     Vercel env settings — never in chat/git;
   - run `cargo run --bin migrate` (or CI) against the direct URL;
   - smoke test `/health`, `/docs`, register → create task on the live URL;
   - use a separate database branch + env values for Preview.
4. Update the README live URL once deployed, then use the resume bullets.

## Open problems / not verified yet

- Local `cargo` verification was impossible in the build sandbox (no Rust
  toolchain, crates.io unreachable) — CI is the compiler of record; fix any
  first-run clippy/test findings there before merging.
- Live Vercel deploy pending user-provided database + env vars (see README
  "Deploy on Vercel" click-by-click). No secrets were shared in chat or code.
- `rate_limits` rows for old windows accumulate; prune with the SQL noted
  in the initial migration when volume matters.
