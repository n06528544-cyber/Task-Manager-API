# Interview prep — questions about this codebase

## Explain refresh-token rotation and reuse detection

Login creates a *family* containing one opaque refresh token (256 random
bits; only its SHA-256 hash is stored). Each refresh revokes the presented
token and issues a successor in the same family. If a client ever presents
an already-revoked token, someone still holds an old copy — treat it as
theft: revoke the whole family and force re-login. Access tokens stay
separate: short-lived (15 min) HS256 JWTs, verified statelessly, so normal
requests need no database lookup.

## Why does another user's task return 404 and not 403?

Every task query carries `AND user_id = $caller`. A miss is
indistinguishable from "does not exist", so the API leaks nothing about
other users' ids. A 403 would confirm the task exists — an IDOR probing
oracle. Ownership is enforced in the repository layer, so handlers cannot
forget it.

## How does optimistic locking use `version`?

PATCH sends the version it read. The SQL update only matches
`WHERE version = $expected` and sets `version = version + 1`. Postgres
row-locks serialise concurrent patches: one matches, the other updates zero
rows and the service answers `409` with `details.current_version`. The
integration test fires two concurrent patches and asserts exactly one wins.

## Connection pooling on serverless?

Each warm function instance builds one small sqlx pool (max 5 here) in
`main`, reused across requests in that instance — but instances multiply,
so per-instance pools must stay small and point at the provider's pooled
endpoint (Neon/Supabase pooler). Migrations never run at startup (slow,
DDL rights, multi-instance races); CI runs them with a direct URL.

## Why is the rate limiter in Postgres?

In-memory counters are per-instance: on serverless there are many
instances, each with its own counter, so limits would be meaningless.
A `rate_limits` table with one atomic upsert-and-increment per attempt
(`INSERT … ON CONFLICT DO UPDATE … RETURNING count`) gives a shared fixed
window with no extra service.

## Why runtime sqlx queries instead of `query!` macros?

`query!` needs a live DB (or a committed `.sqlx` cache) at *build* time;
Vercel builds from source possibly before a database exists. Runtime
queries trade compile-time SQL checking for a build that works anywhere,
with integration tests against real Postgres catching mistakes in CI.
See ADR-004 for when to revisit.

## Cursor vs OFFSET pagination?

Keyset pagination stores the last row's `(sort_key, id)` and filters
`(created_at, id) < cursor`. Pages are stable while rows are inserted,
and cost stays constant because the index is walked, not skipped. The
API fetches `limit + 1` rows to know whether a next page exists.

## One bug you fixed?

(Tell it from the actual CI history of this repo — e.g. the first compile
error found by GitHub Actions and how the failing check traced back to the
root cause. Keep the story specific: symptom, log line, cause, fix,
regression test.)

## Scaling limits of this design?

Argon2id is deliberately expensive (~a few hundred ms), so login/register
throughput per instance is bounded — that is the point. Rate-limit rows
accumulate per window (prune periodically). The Vercel Rust runtime is
Beta; the Docker/local binary path (`src/bin/local.rs`) is the escape
hatch if the runtime blocks a needed feature.
