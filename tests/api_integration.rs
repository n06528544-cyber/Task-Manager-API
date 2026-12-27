//! Integration tests against a real Postgres database.
//!
//! Set `DATABASE_URL` (CI provides a Postgres service). Without it the
//! tests skip themselves so plain `cargo test` still runs the unit suite.
//!
//! Covered: register/login/me happy paths, invalid input, unauthorized
//! access, cross-user isolation (404), refresh-token rotation + reuse
//! revoking the family, logout, cursor pagination edges, optimistic-locking
//! conflicts (sequential and concurrent), rate limiting, the shared error
//! envelope, and the docs/health routes.

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use serde_json::{Value, json};
use sqlx_postgres::PgPool;
use sqlx_postgres::PgPoolOptions;
use tower::ServiceExt;
use uuid::Uuid;

use taskforge_api::config::Config;
use taskforge_api::{AppState, router};

struct TestApp {
    app: Router,
    #[allow(dead_code)]
    pool: PgPool,
}

async fn test_app() -> Option<TestApp> {
    test_app_with_config(|_| {}).await
}

async fn test_app_with_config(mut modify: impl FnMut(&mut Config)) -> Option<TestApp> {
    let database_url = match std::env::var("DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => {
            eprintln!("skipping integration test: DATABASE_URL is not set");
            return None;
        }
    };
    taskforge_api::init_tracing();
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .connect(&database_url)
        .await
        .expect("connect to test database");
    taskforge_api::run_migrations(&pool)
        .await
        .expect("run migrations on test database");

    let mut config = Config::with_defaults(database_url);
    // Generous limits by default so parallel tests never trip each other;
    // the rate-limit test installs its own tiny limit.
    config.login_rate_limit = 100_000;
    config.register_rate_limit = 100_000;
    modify(&mut config);

    let state = AppState {
        pool: pool.clone(),
        config: Arc::new(config),
    };
    Some(TestApp {
        app: router(state),
        pool,
    })
}

fn unique_email() -> String {
    format!("user-{}@example.com", Uuid::new_v4())
}

async fn send(
    app: &Router,
    method: Method,
    path: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value, HeaderMap) {
    send_with_headers(app, method, path, token, body, Vec::new()).await
}

async fn send_with_headers(
    app: &Router,
    method: Method,
    path: &str,
    token: Option<&str>,
    body: Option<Value>,
    extra_headers: Vec<(&str, String)>,
) -> (StatusCode, Value, HeaderMap) {
    let mut builder = Request::builder().method(method).uri(path);
    if let Some(token) = token {
        builder = builder.header(axum::http::header::AUTHORIZATION, format!("Bearer {token}"));
    }
    for (name, value) in extra_headers {
        builder = builder.header(name, value);
    }
    let body_bytes = match &body {
        Some(value) => {
            builder = builder.header(axum::http::header::CONTENT_TYPE, "application/json");
            serde_json::to_vec(value).expect("serialize request body")
        }
        None => Vec::new(),
    };
    let request = builder.body(Body::from(body_bytes)).expect("build request");
    let response = app.clone().oneshot(request).await.expect("oneshot");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read response body");
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
    };
    (status, value, headers)
}

async fn register_user(app: &Router) -> (String, String, String) {
    let email = unique_email();
    let (status, body, _) = send(
        app,
        Method::POST,
        "/api/v1/auth/register",
        None,
        Some(json!({ "email": email, "password": "correct horse battery" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "register failed: {body}");
    let access = body["access_token"]
        .as_str()
        .expect("access_token")
        .to_owned();
    let refresh = body["refresh_token"]
        .as_str()
        .expect("refresh_token")
        .to_owned();
    assert_eq!(body["token_type"], "Bearer");
    assert_eq!(body["user"]["email"], email);
    (access, refresh, email)
}

async fn create_task(app: &Router, token: &str, title: &str) -> Value {
    let (status, body, _) = send(
        app,
        Method::POST,
        "/api/v1/tasks",
        Some(token),
        Some(json!({ "title": title })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "create task failed: {body}");
    body
}

#[tokio::test]
async fn health_ready_and_docs_routes() {
    let Some(test) = test_app().await else { return };

    let (status, body, _) = send(&test.app, Method::GET, "/health", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "ok");

    let (status, body, _) = send(&test.app, Method::GET, "/ready", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "ready");

    let (status, openapi, _) = send(&test.app, Method::GET, "/openapi.json", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(openapi["paths"].get("/api/v1/tasks").is_some(), "{openapi}");
    assert!(openapi["paths"].get("/api/v1/auth/refresh").is_some());

    let (status, _, _) = send(&test.app, Method::GET, "/docs", None, None).await;
    assert!(
        status == StatusCode::OK || status.is_redirection(),
        "docs should serve (or redirect to) Swagger UI, got {status}"
    );
}

#[tokio::test]
async fn register_login_and_me_flow() {
    let Some(test) = test_app().await else { return };
    let app = &test.app;

    let (access, refresh, email) = register_user(app).await;
    assert!(!access.is_empty() && !refresh.is_empty());

    // Registering the same email with different casing conflicts (409).
    let (status, body, _) = send(
        app,
        Method::POST,
        "/api/v1/auth/register",
        None,
        Some(json!({
            "email": email.to_uppercase(),
            "password": "another-password-1"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "email_taken");

    // Login with the correct password works, case-insensitively.
    let (status, body, _) = send(
        app,
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(json!({ "email": email.to_uppercase(), "password": "correct horse battery" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Wrong password and unknown email both collapse to the same 401.
    for payload in [
        json!({ "email": email, "password": "wrong password" }),
        json!({ "email": unique_email(), "password": "correct horse battery" }),
    ] {
        let (status, body, _) =
            send(app, Method::POST, "/api/v1/auth/login", None, Some(payload)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
        assert_eq!(body["error"]["code"], "invalid_credentials");
    }

    // /me with the access token from registration.
    let (status, body, _) = send(app, Method::GET, "/api/v1/me", Some(&access), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["email"], email);
}

#[tokio::test]
async fn invalid_input_is_rejected_with_details() {
    let Some(test) = test_app().await else { return };
    let app = &test.app;

    let (status, body, _) = send(
        app,
        Method::POST,
        "/api/v1/auth/register",
        None,
        Some(json!({ "email": "not-an-email", "password": "short" })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"]["code"], "validation_error");
    assert!(
        body["error"]["details"]["email"].as_array().is_some(),
        "{body}"
    );
    assert!(body["error"]["details"]["password"].as_array().is_some());

    let (access, _, _) = register_user(app).await;

    // Blank and over-long titles fail validation (422)...
    for payload in [
        json!({ "title": "   " }),
        json!({ "title": "x".repeat(201) }),
    ] {
        let (status, body, _) = send(
            app,
            Method::POST,
            "/api/v1/tasks",
            Some(&access),
            Some(payload),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    }

    // ...while an unknown field is rejected as a malformed body (400):
    // DTOs use deny_unknown_fields to stop mass-assignment style payloads.
    let (status, body, _) = send(
        app,
        Method::POST,
        "/api/v1/tasks",
        Some(&access),
        Some(json!({ "title": "ok", "surprise": true })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

#[tokio::test]
async fn unauthorized_requests_are_rejected() {
    let Some(test) = test_app().await else { return };
    let app = &test.app;

    for (method, path) in [
        (Method::GET, "/api/v1/tasks"),
        (Method::POST, "/api/v1/tasks"),
        (Method::GET, "/api/v1/me"),
    ] {
        let (status, body, _) = send(app, method, path, None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
        assert_eq!(body["error"]["code"], "invalid_token");
        assert!(
            body["error"]["request_id"]
                .as_str()
                .is_some_and(|id| !id.is_empty()),
            "error envelope must carry a request_id: {body}"
        );
    }

    let (status, _, _) = send(
        app,
        Method::GET,
        "/api/v1/tasks",
        Some("definitely-not-a-jwt"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn tasks_crud_and_cross_user_isolation() {
    let Some(test) = test_app().await else { return };
    let app = &test.app;

    let (alice_token, _, _) = register_user(app).await;
    let (bob_token, _, _) = register_user(app).await;

    let task = create_task(app, &alice_token, "Alice's task").await;
    assert_eq!(task["version"], 1);
    assert_eq!(task["status"], "todo");
    assert_eq!(task["priority"], "medium");
    let task_id = task["id"].as_str().expect("task id").to_owned();

    // Bob cannot see, patch, or delete Alice's task: all 404, never 403.
    let (status, _, _) = send(
        app,
        Method::GET,
        &format!("/api/v1/tasks/{task_id}"),
        Some(&bob_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _, _) = send(
        app,
        Method::PATCH,
        &format!("/api/v1/tasks/{task_id}"),
        Some(&bob_token),
        Some(json!({ "title": "hijacked", "version": 1 })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _, _) = send(
        app,
        Method::DELETE,
        &format!("/api/v1/tasks/{task_id}"),
        Some(&bob_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Alice can patch (with the current version) and delete.
    let (status, body, _) = send(
        app,
        Method::PATCH,
        &format!("/api/v1/tasks/{task_id}"),
        Some(&alice_token),
        Some(json!({ "title": "Alice's task, renamed", "status": "in_progress", "version": 1 })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["version"], 2);
    assert_eq!(body["status"], "in_progress");

    let (status, _, _) = send(
        app,
        Method::DELETE,
        &format!("/api/v1/tasks/{task_id}"),
        Some(&alice_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, _, _) = send(
        app,
        Method::GET,
        &format!("/api/v1/tasks/{task_id}"),
        Some(&alice_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn stale_version_patch_conflicts() {
    let Some(test) = test_app().await else { return };
    let app = &test.app;
    let (token, _, _) = register_user(app).await;
    let task = create_task(app, &token, "versioned").await;
    let task_id = task["id"].as_str().expect("id").to_owned();

    // First patch with version 1 succeeds and bumps to 2.
    let (status, body, _) = send(
        app,
        Method::PATCH,
        &format!("/api/v1/tasks/{task_id}"),
        Some(&token),
        Some(json!({ "title": "v2", "version": 1 })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Replaying version 1 now conflicts and reports the current version.
    let (status, body, _) = send(
        app,
        Method::PATCH,
        &format!("/api/v1/tasks/{task_id}"),
        Some(&token),
        Some(json!({ "title": "v2 again", "version": 1 })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "conflict");
    assert_eq!(body["error"]["details"]["current_version"], 2);
}

#[tokio::test]
async fn concurrent_patches_exactly_one_wins() {
    let Some(test) = test_app().await else { return };
    let app = &test.app;
    let (token, _, _) = register_user(app).await;
    let task = create_task(app, &token, "contended").await;
    let task_id = task["id"].as_str().expect("id").to_owned();
    let path = format!("/api/v1/tasks/{task_id}");

    let first = send(
        app,
        Method::PATCH,
        &path,
        Some(&token),
        Some(json!({ "title": "writer one", "version": 1 })),
    );
    let second = send(
        app,
        Method::PATCH,
        &path,
        Some(&token),
        Some(json!({ "title": "writer two", "version": 1 })),
    );
    let (one, two) = tokio::join!(first, second);
    let statuses: BTreeSet<u16> = [one.0.as_u16(), two.0.as_u16()].into_iter().collect();
    assert_eq!(
        statuses,
        BTreeSet::from([StatusCode::OK.as_u16(), StatusCode::CONFLICT.as_u16()]),
        "exactly one concurrent patch must win: {statuses:?}"
    );
}

#[tokio::test]
async fn cursor_pagination_edges() {
    let Some(test) = test_app().await else { return };
    let app = &test.app;
    let (token, _, _) = register_user(app).await;
    for i in 0..3 {
        create_task(app, &token, &format!("task number {i}")).await;
    }

    // Page 1 of 2 (newest first by default).
    let (status, page1, _) = send(
        app,
        Method::GET,
        "/api/v1/tasks?limit=2",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page1}");
    assert_eq!(page1["items"].as_array().expect("items").len(), 2);
    let cursor = page1["next_cursor"]
        .as_str()
        .expect("next_cursor")
        .to_owned();
    assert_eq!(page1["items"][0]["title"], "task number 2");

    // Page 2 has the remaining task and no further cursor.
    let (status, page2, _) = send(
        app,
        Method::GET,
        &format!("/api/v1/tasks?limit=2&cursor={cursor}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page2}");
    assert_eq!(page2["items"].as_array().expect("items").len(), 1);
    assert_eq!(page2["items"][0]["title"], "task number 0");
    assert!(page2["next_cursor"].is_null(), "{page2}");

    // limit=0 / limit>100 and a garbage cursor are validation errors.
    for path in [
        "/api/v1/tasks?limit=0",
        "/api/v1/tasks?limit=101",
        "/api/v1/tasks?cursor=!!!garbage!!!",
        "/api/v1/tasks?status=banana",
    ] {
        let (status, body, _) = send(app, Method::GET, path, Some(&token), None).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{path}: {body}");
    }

    // Status filter works, and a cursor from a different sort is rejected.
    let (status, body, _) = send(
        app,
        Method::GET,
        "/api/v1/tasks?status=todo",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"].as_array().expect("items").len(), 3);

    let (status, body, _) = send(
        app,
        Method::GET,
        &format!("/api/v1/tasks?sort=created_at_asc&cursor={cursor}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[tokio::test]
async fn refresh_rotation_and_reuse_revokes_family() {
    let Some(test) = test_app().await else { return };
    let app = &test.app;
    let (_, refresh1, _) = register_user(app).await;

    // First refresh rotates: new pair issued.
    let (status, body, _) = send(
        app,
        Method::POST,
        "/api/v1/auth/refresh",
        None,
        Some(json!({ "refresh_token": refresh1 })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let refresh2 = body["refresh_token"].as_str().expect("refresh2").to_owned();
    assert_ne!(refresh2, refresh1);

    // Reusing the already-rotated token is detected as theft...
    let (status, body, _) = send(
        app,
        Method::POST,
        "/api/v1/auth/refresh",
        None,
        Some(json!({ "refresh_token": refresh1 })),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"]["code"], "token_reuse_detected");

    // ...and the whole family is revoked, so even the newest token fails.
    let (status, body, _) = send(
        app,
        Method::POST,
        "/api/v1/auth/refresh",
        None,
        Some(json!({ "refresh_token": refresh2 })),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
}

#[tokio::test]
async fn logout_revokes_refresh_token() {
    let Some(test) = test_app().await else { return };
    let app = &test.app;
    let (_, refresh, _) = register_user(app).await;

    let (status, _, _) = send(
        app,
        Method::POST,
        "/api/v1/auth/logout",
        None,
        Some(json!({ "refresh_token": refresh })),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    // The logged-out token can no longer be refreshed (revoked => detected
    // as reuse on presentation).
    let (status, body, _) = send(
        app,
        Method::POST,
        "/api/v1/auth/refresh",
        None,
        Some(json!({ "refresh_token": refresh })),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
}

#[tokio::test]
async fn register_rate_limit_returns_429() {
    // A unique IP per run keeps this test independent of shared DB history.
    let ip = format!("198.51.100.{}", Uuid::new_v4().as_u128() % 250 + 1);
    let Some(test) = test_app_with_config(|config| {
        config.register_rate_limit = 2;
    })
    .await
    else {
        return;
    };
    let app = &test.app;

    for _ in 0..2 {
        let (status, body, _) = send_with_headers(
            app,
            Method::POST,
            "/api/v1/auth/register",
            None,
            Some(json!({
                "email": unique_email(),
                "password": "correct horse battery"
            })),
            vec![("x-forwarded-for", ip.clone())],
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }

    let (status, body, _) = send_with_headers(
        app,
        Method::POST,
        "/api/v1/auth/register",
        None,
        Some(json!({
            "email": unique_email(),
            "password": "correct horse battery"
        })),
        vec![("x-forwarded-for", ip)],
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(body["error"]["code"], "rate_limited");
}

#[tokio::test]
async fn unknown_route_uses_error_envelope_with_request_id_header() {
    let Some(test) = test_app().await else { return };
    let (status, body, headers) = send_with_headers(
        &test.app,
        Method::GET,
        "/no-such-route",
        None,
        None,
        vec![("x-request-id", "test-request-123".to_owned())],
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"]["code"], "not_found");
    assert_eq!(body["error"]["request_id"], "test-request-123");
    assert_eq!(
        headers
            .get("x-request-id")
            .and_then(|value| value.to_str().ok()),
        Some("test-request-123")
    );
}
