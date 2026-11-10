# Generic `HttpClient` Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace the stub `HttpClient` with a reusable client that owns auth, timeout, error mapping, retries, a shared retry budget, a circuit breaker and connection-pool tuning, and move `ResendEmailSender` onto it.

**Architecture:** `HttpClient` (in `src/lib/infra/clients/http`) wraps `reqwest::Client` and exposes only its own types, so no `reqwest` type crosses its public API. One internal send loop runs every request: breaker check, send, classify the outcome, then retry if the retry table, the budget and the attempt limit all allow it. The breaker and the budget live behind `Arc`, so every clone of a client shares them. `application.rs` builds the client; `ResendEmailSender` only receives it.

**Tech Stack:** Rust 2024, `reqwest` 0.13.5 (`json`, `rustls`, no default features), `tokio`, `thiserror`, `secrecy`, `serde`/`serde_json`, `rand` (jitter), `tracing`, `wiremock` for tests.

**Spec:** `docs/superpowers/specs/2026-11-08-http-client-design.md`

## Global Constraints

- Request and response bodies are JSON only.
- `reqwest` types never appear in the public API of anything under `src/lib/infra/clients/http`.
- Secrets (`SecretString`) never appear in `Debug`, `Display`, error messages or logs. Retry logs carry attempt number, status or error kind and delay, never headers or bodies.
- `HttpError::Status.body` is truncated to 512 bytes and is never part of the error's `Display` or `Debug` output.
- The timeout is per attempt. Retry defaults: 3 attempts, 100 ms base delay, 2 s cap. Breaker defaults: 5 consecutive failures, 30 s open. Budget defaults: ratio 0.2, capacity 10.
- A client's auth wins over a per-request header of the same name.
- `409` is never retried. `POST`/`PATCH` without an `Idempotency-Key` (header name matched case-insensitively) never retry a timeout or a 500, 502 or 504.
- Clones of a client share one circuit breaker, one retry budget and one connection pool.
- Tests are `#[cfg(test)]` modules in the same file as the code they test, using `wiremock`. No tokio paused time (`test-util` is not enabled), so tests use real delays of a few milliseconds.
- Commands run with `SQLX_OFFLINE=true` when no database is running. `make ci.check` must pass at the end. Clippy runs with `-D warnings`.
- Conventional Commits, for example `feat(http-client): ...`.
- The working tree already holds the user's uncommitted stub (`src/lib/infra/clients/http/{mod.rs,http_client.rs}`) and the untracked `docs/superpowers/`. Task 1 replaces the stub; leave the other changes alone.

## Review Focus

- A request future dropped mid-flight while the breaker is half-open (actix cancels handlers when a client disconnects) must not leave the breaker stuck. Tested in Task 5.
- Path joining: base URL with or without a trailing slash, path with or without a leading slash, always exactly one `/`. Tested in Task 2.
- `Retry-After` that is huge, zero, or not a plain number of seconds must be capped, honoured, or ignored without panicking. Tested in Task 3.
- `max_attempts` of 0 still makes one attempt. Tested in Task 3.
- An invalid header name or value from the caller, a 2xx with an empty body passed to `json::<T>()`, and a non-UTF-8 error body must each give an `HttpError`, not a panic. Tested in Tasks 1 and 2.

## File Structure

All under `src/lib/infra/clients/http/`:

- `mod.rs`: module declarations only.
- `error.rs`: `HttpError`.
- `auth.rs`: `Auth` and its redacted `Debug`.
- `request.rs`: `RequestOptions`.
- `response.rs`: `HttpResponse`.
- `pool.rs`: `PoolPolicy`.
- `retry.rs`: `RetryPolicy`, the pure retry decision, backoff.
- `budget.rs`: `RetryBudget` (Task 4).
- `breaker.rs`: `CircuitBreakerPolicy`, `CircuitBreaker`, `Permit` (Task 5).
- `http_client.rs`: `HttpClient`, `HttpClientBuilder` and the send loop.

Modified elsewhere: `Cargo.toml`, `src/lib/outbound/email/resend_email_sender.rs`, `src/lib/app/application.rs`.

---

### Task 1: Error, options, response and auth types

**Files:**
- Modify: `Cargo.toml` (move `serde_json = "1.0.154"` and `rand = "0.10.3"` from `[dev-dependencies]` to `[dependencies]`)
- Replace: `src/lib/infra/clients/http/mod.rs`, `src/lib/infra/clients/http/http_client.rs` (reduce to an empty placeholder for now: a doc comment only)
- Create: `error.rs`, `auth.rs`, `request.rs`, `response.rs` (each with its own `#[cfg(test)]` module)

**Interfaces:**
- Produces:
  - `pub enum HttpError { Timeout, Connection, Status { status: u16, body: String }, Decode, InvalidRequest { reason: String }, CircuitOpen }`, deriving `thiserror::Error`. `Debug` is a manual impl that prints `Status { status, .. }` without the body.
  - `pub const MAX_ERROR_BODY_BYTES: usize = 512;` and `pub(super) fn truncated_body(bytes: &[u8]) -> String` (lossy UTF-8, cut at or below 512 bytes on a char boundary).
  - `pub enum Auth { None, Bearer(SecretString), Basic { username: String, password: SecretString }, Header { name: String, value: SecretString } }`, `Clone`, with a manual `Debug` that prints the variant and `[REDACTED]` for every secret.
  - `pub struct RequestOptions` (`Default`, `Clone`, `Debug`) with `new() -> Self`, `with_header(self, name: impl Into<String>, value: impl Into<String>) -> Self`, `with_idempotency_key(self, key: impl Into<String>) -> Self` (sets `Idempotency-Key`), `pub(super) fn headers(&self) -> &[(String, String)]`, `pub(super) fn has_idempotency_key(&self) -> bool` (case-insensitive name match).
  - `pub struct HttpResponse` with `status(&self) -> u16`, `json<T: DeserializeOwned>(&self) -> Result<T, HttpError>` and `pub(super) fn new(status: u16, body: Vec<u8>) -> Self`.

- [ ] **Step 1: Write the failing tests**
  - `error.rs`: `status_error_debug_and_display_omit_the_body` (a `Status { status: 422, body: "ursula@example.com".into() }` formats with neither `{:?}` nor `{}` containing `"ursula"`); `truncated_body_is_at_most_512_bytes_and_valid_utf8` (input of 600 `é` characters gives a `String` of at most 512 bytes); `truncated_body_survives_non_utf8_bytes` (input `[0xff, 0xfe]` does not panic).
  - `auth.rs`: `debug_never_shows_secrets`, which formats each of `Bearer("s3cret")`, `Basic { password: "s3cret" }` and `Header { value: "s3cret" }` with `{:?}` and asserts the output does not contain `s3cret`.
  - `request.rs`: `idempotency_key_is_detected_case_insensitively` (`with_header("idempotency-key", "k")` gives `has_idempotency_key() == true`; `RequestOptions::new()` gives `false`); `with_idempotency_key_sets_the_canonical_header` (headers contain `("Idempotency-Key", "k")`).
  - `response.rs`: `json_decodes_the_body` (`{"id":"1"}` into a struct with `id: String`); `empty_body_is_a_decode_error_not_a_panic` (`json::<serde_json::Value>()` on an empty body matches `Err(HttpError::Decode)`).

- [ ] **Step 2: Run to verify failure**

Run: `SQLX_OFFLINE=true cargo test --lib infra::clients::http`
Expected: FAIL to compile (types not defined).

- [ ] **Step 3: Implement the types with the signatures above**, one file each, and declare them in `mod.rs` (`pub mod auth; pub mod error; pub mod http_client; pub mod request; pub mod response;`). Redaction is done by hand-written `Debug` impls, not derives.

- [ ] **Step 4: Run to verify pass**

Run: `SQLX_OFFLINE=true cargo test --lib infra::clients::http`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml Cargo.lock src/lib/infra/clients/http
git commit -m "feat(http-client): add error, auth, request options and response types"
```

---

### Task 2: `HttpClient` core without retries

**Files:**
- Create: `src/lib/infra/clients/http/pool.rs`
- Modify: `src/lib/infra/clients/http/http_client.rs`, `mod.rs` (add `pub mod pool;`)
- Test: `#[cfg(test)]` module in `http_client.rs`

**Interfaces:**
- Consumes: Task 1 types.
- Produces:
  - `pub struct PoolPolicy { pub connect_timeout: Duration, pub idle_timeout: Duration, pub max_idle_per_host: usize, pub tcp_keepalive: Duration }` with `Default` (5 s, 90 s, 8, 60 s) and `pub(super) fn apply(&self, builder: reqwest::ClientBuilder) -> reqwest::ClientBuilder`.
  - `pub struct HttpClient` (`Clone`, manual `Debug` showing `base_url` and the redacted `Auth`) and `pub struct HttpClientBuilder`.
  - `HttpClient::builder(base_url: impl Into<String>) -> HttpClientBuilder`.
  - `HttpClientBuilder::{auth(self, Auth) -> Self, timeout(self, Duration) -> Self, connection_pool(self, PoolPolicy) -> Self, build(self) -> Result<HttpClient, anyhow::Error>}`. Default auth is `Auth::None`; default timeout is 10 s.
  - `HttpClient::{get, delete}(&self, path: &str, options: RequestOptions) -> Result<HttpResponse, HttpError>` and `HttpClient::{post, put, patch}<B: Serialize + ?Sized>(&self, path: &str, body: &B, options: RequestOptions) -> Result<HttpResponse, HttpError>`.
  - A private `async fn send(&self, method: Method, path: &str, body: Option<Vec<u8>>, options: RequestOptions) -> Result<HttpResponse, HttpError>` where `Method` is a private enum of the five methods. Tasks 3 to 5 extend this function.

- [ ] **Step 1: Write the failing tests** (a `client(server: &MockServer)` helper builds a client with a 5 s timeout):
  - `each_method_sends_the_right_method_path_and_json_body`: for `get`, `delete`, `post`, `put`, `patch`, mount a mock matching method, path `/things` and (for body methods) `body_json(json!({"a":1}))` plus `Content-Type: application/json`, call, and assert 200 and `expect(1)`.
  - `bearer_basic_and_custom_header_auth_reach_the_wire`: three clients; assert `Authorization: Bearer k`, `Authorization: Basic <base64 of "u:p">` (use `wiremock::matchers::basic_auth("u", "p")`) and `X-Api-Key: k`.
  - `auth_wins_over_a_request_header_with_the_same_name`: bearer client plus `with_header("Authorization", "evil")`; mock matches `Authorization: Bearer k` only.
  - `request_headers_are_sent`: `with_idempotency_key("abc")` reaches the server as `Idempotency-Key: abc`.
  - `joins_the_path_with_exactly_one_slash`: for base URL `{uri}` and `{uri}/`, and paths `things` and `/things`, all four combinations hit `/things`.
  - `non_2xx_is_a_status_error_with_a_truncated_body`: 422 with a 2,000-byte body gives `HttpError::Status { status: 422, body }` with `body.len() <= 512`.
  - `non_utf8_error_body_does_not_panic`: 400 with body bytes `[0xff, 0xfe]` gives `Status`.
  - `a_slow_server_is_a_timeout_error`: 100 ms timeout, server delays 2 s, matches `Err(HttpError::Timeout)`.
  - `an_unreachable_server_is_a_connection_error`: bind a `TcpListener` on port 0, record the address, drop the listener, request it, matches `Err(HttpError::Connection)`.
  - `an_invalid_header_is_rejected_before_sending`: `with_header("bad header\n", "v")` gives `Err(HttpError::InvalidRequest { .. })` and the server received no requests.
  - `an_unserializable_body_is_an_invalid_request`: a `HashMap<(i32, i32), i32>` body (non-string keys) gives `InvalidRequest`.
  - `a_non_json_2xx_body_is_a_decode_error`: 200 with body `not json`, `.json::<Value>()` gives `Decode`.
  - `debug_does_not_show_the_api_key`.

- [ ] **Step 2: Run to verify failure**

Run: `SQLX_OFFLINE=true cargo test --lib infra::clients::http::http_client`
Expected: FAIL to compile.

- [ ] **Step 3: Implement.** Build the `reqwest::Client` in `build()` with the timeout and `PoolPolicy::apply`. In `send`: join the URL with `format!("{}/{}", base.trim_end_matches('/'), path.trim_start_matches('/'))`; build a `HeaderMap` from the options (invalid name or value gives `InvalidRequest`), then `insert` the auth header afterwards so it replaces any collision, marking the auth value `set_sensitive(true)`; send JSON bodies as bytes with `Content-Type: application/json`. Map reqwest errors by checking `is_connect()` first (`Connection`), then `is_timeout()` (`Timeout`). Non-2xx reads the body with `truncated_body` into `Status`. Serialize bodies once, up front, with `serde_json::to_vec`.

- [ ] **Step 4: Run to verify pass**

Run: `SQLX_OFFLINE=true cargo test --lib infra::clients::http`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/lib/infra/clients/http
git commit -m "feat(http-client): add HttpClient with auth, headers, timeout and pool settings"
```

---

### Task 3: Retries

**Files:**
- Create: `src/lib/infra/clients/http/retry.rs`
- Modify: `http_client.rs` (send loop, builder `retry`), `mod.rs`
- Test: `#[cfg(test)]` modules in `retry.rs` and `http_client.rs`

**Interfaces:**
- Consumes: Task 2 `send` and `Method`.
- Produces:
  - `pub struct RetryPolicy { pub max_attempts: u32, pub base_delay: Duration, pub max_delay: Duration, pub budget_ratio: f64, pub budget_capacity: u32 }` with `Default` (3, 100 ms, 2 s, 0.2, 10). The two budget fields are used by Task 4.
  - `pub(super) enum Failure { Connection, Timeout, Status(u16) }` and `pub(super) fn should_retry(idempotent_method: bool, has_idempotency_key: bool, failure: &Failure) -> bool`, which is exactly the retry table in the spec. `GET`, `PUT`, `DELETE` count as idempotent.
  - `pub(super) fn backoff(policy: &RetryPolicy, attempt: u32) -> Duration` (full jitter: random between zero and `min(max_delay, base_delay * 2^(attempt-1))`).
  - `pub(super) fn retry_after(value: &str, policy: &RetryPolicy) -> Option<Duration>` (a plain number of seconds, capped at `max_delay`; anything else gives `None`).
  - `HttpClientBuilder::retry(self, RetryPolicy) -> Self`. Without it, the client uses `RetryPolicy::default()`.

- [ ] **Step 1: Write the failing tests**
  - `retry.rs`, one test per table row group, asserting `should_retry`: `idempotent_methods_retry_connection_timeout_and_5xx_but_not_409_or_404` (Connection, Timeout, 429, 500, 502, 503, 504 true; 409, 404, 422 false); `non_idempotent_without_a_key_retries_only_when_the_request_was_not_processed` (Connection, 429, 503 true; Timeout, 500, 502, 504, 409, 404 false); `non_idempotent_with_a_key_also_retries_timeout_and_500_502_504_but_not_409`.
  - `retry.rs`: `backoff_never_exceeds_the_cap` (attempt 30 with the default policy stays at or under 2 s); `retry_after_parses_seconds_and_caps_them` (`"1"` with a 2 s cap gives 1 s; `"3600"` gives 2 s; `"0"` gives 0); `retry_after_ignores_non_numeric_values` (an HTTP-date string and `""` and `"-5"` give `None`).
  - `http_client.rs`, with a test policy of `base_delay` 1 ms, `max_delay` 20 ms, `max_attempts` 3, and mocks built with `up_to_n_times` then a fallback, counting `server.received_requests()`:
    - `get_retries_a_500_then_succeeds` (500 once, then 200: 2 requests).
    - `post_without_a_key_does_not_retry_a_500` (1 request, `Status 500`).
    - `post_without_a_key_does_not_retry_a_timeout` (1 request, `Timeout`).
    - `post_with_a_key_retries_a_500_and_a_timeout` (two tests; each makes 2 requests).
    - `post_retries_503_and_429_even_without_a_key`.
    - `post_retries_connection_errors_even_without_a_key` (a closed port, `max_attempts` 3, 1 ms delay: the final error is `Connection` and the call returns promptly).
    - `put_and_delete_retry_a_500_and_patch_does_not_without_a_key`.
    - `a_409_is_never_retried`, with and without a key (1 request each).
    - `other_4xx_is_not_retried`.
    - `attempts_stop_at_max_attempts_and_the_last_failure_is_returned` (always 500: 3 requests, `Status 500`).
    - `max_attempts_of_zero_still_makes_one_attempt`.
    - `retry_after_is_honoured_but_capped` (503 with `Retry-After: 3600`, then 200, `max_delay` 50 ms: succeeds in under 1 s with 2 requests).

- [ ] **Step 2: Run to verify failure**

Run: `SQLX_OFFLINE=true cargo test --lib infra::clients::http`
Expected: FAIL (types not defined, then retry tests failing).

- [ ] **Step 3: Implement.** Wrap the single-attempt code from Task 2 in the loop: `for attempt in 1..=max(max_attempts, 1)`. On failure, build a `Failure`, call `should_retry`, and sleep with `tokio::time::sleep` for the `Retry-After` delay (only for 429 and 503, when the header parses) or the backoff. Log each retry with `tracing::warn!` carrying `attempt`, the status or error kind, and `delay_ms`, and nothing else. When no retry happens, return the last `HttpError`. The response needs its `Retry-After` header read before the body is consumed.

- [ ] **Step 4: Run to verify pass**

Run: `SQLX_OFFLINE=true cargo test --lib infra::clients::http`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/lib/infra/clients/http
git commit -m "feat(http-client): retry safe failures and idempotent requests with backoff"
```

---

### Task 4: Shared retry budget

**Files:**
- Create: `src/lib/infra/clients/http/budget.rs`
- Modify: `http_client.rs` (hold an `Arc<RetryBudget>`, deposit and withdraw in the loop), `mod.rs`
- Test: `#[cfg(test)]` in `budget.rs` and `http_client.rs`

**Interfaces:**
- Consumes: `RetryPolicy.budget_ratio` and `budget_capacity` (Task 3).
- Produces: `pub(super) struct RetryBudget` with `new(ratio: f64, capacity: u32) -> Self`, `deposit(&self)` (adds `ratio`, capped at `capacity`), `try_withdraw(&self) -> bool` (takes 1 if the balance is at least 1). The balance starts at `capacity`. It is a `Mutex<f64>` inside, and the client holds it in an `Arc`, so clones share it.

- [ ] **Step 1: Write the failing tests**
  - `budget.rs`: `starts_full_and_runs_out` (capacity 3: three withdrawals succeed, the fourth fails); `deposits_refill_at_the_ratio_and_cap_at_capacity` (ratio 0.5, capacity 2: after emptying, two deposits allow one withdrawal; 100 deposits never allow more than 2 withdrawals); `is_safe_to_use_from_many_threads` (8 threads each withdrawing 10 times against capacity 20 yield exactly 20 successes).
  - `http_client.rs`: `retries_stop_when_the_budget_is_spent` (policy `budget_capacity` 1 and `budget_ratio` 0.0, server always 500, `get` twice: the first call makes 2 requests, the second makes 1); `clones_share_one_budget` (same setup; the first call on the original client and the second on a clone behave the same).

- [ ] **Step 2: Run to verify failure**

Run: `SQLX_OFFLINE=true cargo test --lib infra::clients::http`
Expected: FAIL.

- [ ] **Step 3: Implement.** The loop calls `budget.deposit()` once per call, before the first attempt, and `budget.try_withdraw()` after the other retry conditions pass and before sleeping. A refused withdrawal returns the last failure and logs `tracing::warn!("retry budget exhausted")`.

- [ ] **Step 4: Run to verify pass**

Run: `SQLX_OFFLINE=true cargo test --lib infra::clients::http`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/lib/infra/clients/http
git commit -m "feat(http-client): add a retry budget shared across a client's requests"
```

---

### Task 5: Circuit breaker

**Files:**
- Create: `src/lib/infra/clients/http/breaker.rs`
- Modify: `http_client.rs` (hold an `Arc` breaker, builder `circuit_breaker`, check before every attempt), `mod.rs`
- Test: `#[cfg(test)]` in `breaker.rs` and `http_client.rs`

**Interfaces:**
- Consumes: the send loop.
- Produces:
  - `pub struct CircuitBreakerPolicy { pub failure_threshold: u32, pub open_duration: Duration }` with `Default` (5, 30 s).
  - `pub(super) struct CircuitBreaker` (cheap to clone, state behind `Arc<Mutex<_>>`) with `new(policy: CircuitBreakerPolicy) -> Self` and `try_acquire(&self) -> Option<Permit>` (`None` means the circuit is open).
  - `pub(super) struct Permit` with `success(self)` and `failure(self)`. Dropping a permit without calling either does nothing for a normal permit, but reopens the breaker for a half-open probe permit.
  - States: closed (counting consecutive failures), open (until `Instant`), half-open (one probe permit out). `failure()` at the threshold opens it. A success closes it and resets the count. After `open_duration`, the next `try_acquire` returns the single probe permit; further calls return `None` while it is out.
  - `HttpClientBuilder::circuit_breaker(self, CircuitBreakerPolicy) -> Self`; the default is `CircuitBreakerPolicy::default()`.

- [ ] **Step 1: Write the failing tests** (breaker tests use an `open_duration` of 30 ms and `std::thread::sleep`):
  - `breaker.rs`: `opens_after_the_threshold_of_consecutive_failures`; `a_success_resets_the_failure_count`; `half_open_lets_exactly_one_probe_through`; `a_successful_probe_closes_the_breaker`; `a_failed_probe_reopens_it_for_a_full_open_duration`; `a_dropped_probe_permit_reopens_it_and_does_not_stick` (acquire the probe, drop it, wait out the open duration, and a new probe is granted); `clones_share_state`.
  - `http_client.rs`, with threshold 2, `open_duration` 30 ms, `max_attempts` 1: `opens_after_repeated_server_failures_and_then_fails_fast` (two 500s, then `Err(HttpError::CircuitOpen)` and the server's request count stays at 2); `429_and_404_do_not_open_it` (five 429s and five 404s leave it closed: the next request still reaches the server); `a_half_open_probe_that_succeeds_closes_it` (server flips from 500 to 200); `a_retry_loop_stops_as_soon_as_the_breaker_opens` (threshold 2, `max_attempts` 5, always 500: exactly 2 requests, final error `CircuitOpen`); `clones_share_one_breaker`.

- [ ] **Step 2: Run to verify failure**

Run: `SQLX_OFFLINE=true cargo test --lib infra::clients::http`
Expected: FAIL.

- [ ] **Step 3: Implement.** In the loop, call `try_acquire()` before every attempt (return `HttpError::CircuitOpen` on `None`) and resolve the permit after classifying: connection errors, timeouts, and 500, 502, 503, 504 call `failure()`; every other outcome, including 429 and other 4xx, calls `success()` because the server answered. Log `tracing::warn!` when the breaker opens and `tracing::info!` when it closes; log nothing else. Hold the permit across the request's `.await`, so a dropped request future drops its permit.

- [ ] **Step 4: Run to verify pass**

Run: `SQLX_OFFLINE=true cargo test --lib infra::clients::http`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/lib/infra/clients/http
git commit -m "feat(http-client): add a circuit breaker shared across a client's requests"
```

---

### Task 6: Migrate `ResendEmailSender` and finish

**Files:**
- Modify: `src/lib/outbound/email/resend_email_sender.rs`, `src/lib/app/application.rs` (the `email_sender` function, around line 112 onwards)

**Interfaces:**
- Consumes: `HttpClient`, `Auth::Bearer`, `RequestOptions::with_idempotency_key`, `HttpError`.
- Produces: `ResendEmailSender::new(http_client: HttpClient, sender: String, app_base_url: String) -> Self` (infallible, since nothing is built any more). It derives `Debug` and `Clone` as before.

- [ ] **Step 1: Adapt and extend the tests.** Change the `sender` helper in the existing test module to build `HttpClient::builder(server.uri()).auth(Auth::Bearer("re_test_key".to_string().into())).timeout(timeout).build().unwrap()` and pass it in. The three existing tests keep their assertions. Add:
  - `sends_a_fresh_idempotency_key_on_each_send`: two sends produce two `Idempotency-Key` headers on the recorded requests, both non-empty, and different from each other.
  - `retries_a_timed_out_send_with_the_same_idempotency_key`: first response delayed past a 100 ms timeout, second a 200; two requests are recorded with identical `Idempotency-Key` values and the call succeeds.

- [ ] **Step 2: Run to verify failure**

Run: `SQLX_OFFLINE=true cargo test --lib outbound::email::resend_email_sender`
Expected: FAIL to compile.

- [ ] **Step 3: Implement.** Drop the `Client`, `api_base_url`, `api_key` and `timeout` from `ResendEmailSender`. `send_confirmation_request` calls `self.http_client.post("/emails", &body, RequestOptions::new().with_idempotency_key(Uuid::new_v4().to_string()))` and maps any `HttpError` with `.context("Resend refused the confirmation request")`. Keep `SendEmailRequest`, the tracing span and the log lines. In `application.rs`, build the client from the `email.resend` settings: `HttpClient::builder(resend.base_url.clone()).auth(Auth::Bearer(resend.api_key.clone())).timeout(Duration::from_millis(resend.timeout_milliseconds)).build()?`, then `ResendEmailSender::new(http_client, settings.sender.clone(), app_base_url.to_string())`. The `email.resend` YAML shape stays unchanged.

- [ ] **Step 4: Run the whole gate**

Run: `cargo fmt --check && make ci.check`
Expected: formatting clean, clippy with `-D warnings` clean, unit and integration suites pass (integration needs Docker running). If Docker is not running, run `make test.unit` plus `cargo clippy --all-targets -- -D warnings` and say the integration suite was not run.

- [ ] **Step 5: Commit**

```bash
git add src/lib
git commit -m "refactor(email): send Resend requests through HttpClient with an idempotency key"
```

---

## Self-Review

- **Spec coverage:** goals, auth, five methods, options and idempotency key (Tasks 1, 2); errors including body redaction (Task 1); retry table, `Retry-After`, backoff, attempt limit (Task 3); budget (Task 4); breaker (Task 5); pool policy (Task 2); `Debug` redaction (Tasks 1, 2); Resend migration, fresh UUID key, unchanged YAML (Task 6); `409` not retried (Task 3 tests); outbox concern is a non-task, recorded in the spec.
- **Plan calls made beyond the spec** (tell the user): the budget fields sit inside `RetryPolicy` instead of a separate policy; `Retry-After` accepts plain seconds only; a breaker permit dropped mid-request counts as a failed probe only when half-open; 429 and other 4xx count as "server answered" and reset the failure count; `serde_json` and `rand` move to regular dependencies.
- **Type consistency:** `Method`, `Failure`, `RetryPolicy`, `RetryBudget`, `CircuitBreaker`, `Permit`, `PoolPolicy` and `HttpError` keep the same names and signatures across tasks.
