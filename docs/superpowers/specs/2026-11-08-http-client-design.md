# Generic `HttpClient`: design

Status: built.

## Intent

Jarida talks to outside HTTP servers, starting with Resend for confirmation emails. Today `ResendEmailSender` builds its own `reqwest::Client` and does the URL joining, bearer auth, JSON encoding and error mapping itself. The next step is to point the application at a generic email server that picks the provider, and later at other servers with other auth schemes (OAuth, Basic).

So the connection plumbing moves into one reusable `HttpClient` in `src/lib/infra/clients/http`. Each API client (`ResendEmailSender` now, `EmailApiRestClient` later) receives an already-configured `HttpClient` and calls `get`, `post`, `put`, `patch` or `delete` with a path and a body. The composition root (`app/application.rs`) is the one place that decides how each `HttpClient` is configured: base URL, auth scheme, timeout, retry policy, circuit breaker, connection pool.

## Goals

- `HttpClient` owns the timeout, authorization, error mapping, retries, circuit breaking and connection pooling. API clients know only their paths and payloads.
- Methods: `get`, `post`, `put`, `patch`, `delete`.
- Auth is chosen per server at construction.
- Callers can pass extra headers per request, for example `Idempotency-Key`.
- Retries are safe by default: a request that might already have been processed is never retried unless the method is idempotent or the caller opted in with an idempotency key.
- A circuit breaker per client stops requests to a server that is failing, so callers fail fast instead of waiting out timeouts.
- A retry budget per client, shared across all requests made through it, stops retries from multiplying load on a server that is already struggling.
- Connection-pool settings are tunable per client through the builder.
- `ResendEmailSender` is migrated onto `HttpClient` in the same change, with its observable behaviour unchanged (same requests on the wire, same error outcomes), apart from the retries, breaker and idempotency key described below.

## Non-goals

- Non-JSON bodies. Request and response bodies are JSON only.
- OAuth. The auth type must leave room for it (see below) but no OAuth variant is built now.
- Renaming `ResendEmailSender` to `EmailApiRestClient` or pointing it at the generic email server. That is a later change.
- New YAML settings for the retry policy, circuit breaker or pool (see "Decisions made by the designer").
- Removing email delivery from the subscribe request path (see "Known concern, for later work").
- Retrying a `409` (see "Known concern, for later work").

## Anti-goals (a failure even if it technically works)

- `HttpClient` retries a non-idempotent request that the server might already have processed, without an idempotency key. For the subscribe flow, that means a duplicate confirmation email.
- Secrets reach logs, `Debug` output or error messages (API keys, Basic passwords, custom auth header values, `Authorization` headers). The recent `fix(telemetry)` work exists to keep this from happening.
- `reqwest` types appear in `HttpClient`'s public API. Callers and their tests import nothing from `reqwest`.
- A breaker or budget that is per clone instead of per client. Clones share one state, otherwise it protects nothing.

## Public shape

### Construction

A builder, since there are now several optional settings:

```rust
HttpClient::builder(base_url)
    .auth(Auth::Bearer(api_key))
    .timeout(Duration::from_secs(10))
    .total_timeout(Duration::from_secs(10))   // optional; default none
    .retry(RetryPolicy::default())
    .circuit_breaker(CircuitBreakerPolicy::default())
    .connection_pool(PoolPolicy::default())
    .max_response_bytes(1 << 20)
    .build()?   // Result<HttpClient, anyhow::Error>
```

`HttpClient` is `Clone` (cheap) and `Debug` with credentials redacted. Clones share the connection pool, the circuit breaker state and the retry budget. `timeout` applies per attempt. `total_timeout` (default none) is a deadline for the whole call, retries and the waits between them included: each attempt's timeout is cut to the time left, so an attempt never runs past it, and a retry is not made unless, after its wait, at least 250 ms of the deadline (or the per-attempt timeout, if shorter) is left: an attempt cut to a few milliseconds would only time out on our side and hide the server's real answer. The last failure is returned instead. With equal `timeout` and `total_timeout`, an attempt that times out leaves no time for a retry, so retries only happen after failures that come back quickly. A path is joined to the base URL with exactly one `/` between them, as `ResendEmailSender` does today. `build()` rejects a base URL that does not parse, is not `http` or `https`, or has credentials, a query string or a fragment, so a bad setting fails at startup. Its error names only the scheme and host, never the URL, which may carry credentials.

### Auth

A closed enum, applied to every request, with secrets held as `SecretString`:

- `None`
- `Bearer(SecretString)`
- `Basic { username, password: SecretString }`
- `Header { name, value: SecretString }`: a custom header such as `X-Api-Key`.

OAuth later becomes another variant that owns its token fetch and cache, which is async and stateful. If many more schemes appear, the enum can become a trait; callers do not change either way. A per-request header never overrides auth: on a name collision the client's auth wins.

### Requests and responses

```rust
client.get(path, RequestOptions::default()).await   -> Result<HttpResponse, HttpError>
client.delete(path, options).await                  -> Result<HttpResponse, HttpError>
client.post(path, &body, options).await             -> Result<HttpResponse, HttpError>
client.put(path, &body, options).await              -> Result<HttpResponse, HttpError>
client.patch(path, &body, options).await            -> Result<HttpResponse, HttpError>
```

- `body` is any `Serialize`, sent as JSON.
- `RequestOptions` carries extra headers, and `with_idempotency_key(key)` sets the `Idempotency-Key` header. This is the only way the client treats a `POST` or `PATCH` as retry-safe.
- Response bodies are read incrementally, never more than needed. A 2xx body may be at most `max_response_bytes` (default 1 MiB): a `Content-Length` over the limit is rejected before the body is read, and a body that grows past it while being read is rejected as soon as it does. Either way the result is `HttpError::ResponseTooLarge`. For a non-2xx answer only the first 512 bytes are read and the rest is dropped unread, so a large error body still gives `Status`, with its body cut. The error body is best-effort: if reading it fails, the status is still returned, with an empty body.
- `HttpResponse` is returned only for 2xx. It exposes `status()` and `json::<T>()`, where `T: DeserializeOwned`. A body that does not decode is `HttpError::Decode`. A caller that ignores the body (as the Resend sender does) just drops it.

### Errors

`HttpError`, a `thiserror` enum, with no `reqwest` types inside:

- `Timeout`
- `Connection`: the request could not reach the server.
- `Status { status, body }`: any non-2xx response, after retries are exhausted. `body` is a field callers can read, truncated to 512 bytes. It is never part of the error's `Display` or `Debug` output, so it cannot reach the logs through the error chain. API clients must not log it either. Resend's 4xx bodies can echo the recipient address.
- `Decode`
- `ResponseTooLarge`: a 2xx body exceeded `max_response_bytes`. It carries no body, is never retried, and does not count as a failure for the circuit breaker, since the server answered.
- `InvalidRequest`: the body failed to serialize, or a header name or value is invalid.
- `CircuitOpen`: the breaker was open and nothing was sent. A call whose retry the breaker stopped returns its last attempt's failure instead.

API clients map `HttpError` into their own errors. The Resend sender keeps returning `anyhow::Error` through the `EmailSenderPort`, with context added as it does now.

## Retry behaviour

`RetryPolicy`: maximum total attempts, base delay, maximum delay, with exponential backoff and jitter. Retry decisions are fixed by the table below.

Methods split by HTTP semantics. `GET`, `PUT` and `DELETE` are idempotent, so repeating them is safe. `POST` and `PATCH` are not, so they need an idempotency key.

| Failure | `GET`, `PUT`, `DELETE` | `POST`, `PATCH` without key | `POST`, `PATCH` with key |
|---|---|---|---|
| Connection error (request never got through) | retry | retry | retry |
| 429 | retry | retry | retry |
| Timeout | retry | **no** | retry |
| 500, 502, 503, 504 | retry | **no** | retry |
| 409 | no | no | no |
| Other 4xx | no | no | no |

- Connection error means a failure while connecting. A connection that drops after the request was sent counts as a timeout or a status failure, not a connection error.
- Only a connection error and a 429 prove the request was not processed. A 503 does not: a proxy can answer 503 after the upstream received, and possibly applied, the request. So 503 is treated like the other 5xx.
- On 429 and 503 the `Retry-After` header (in seconds) is honoured when a retry is allowed: a wait within the maximum delay is waited exactly, and when it is longer than the maximum delay the client stops retrying and returns the server's answer, without drawing on the retry budget.
- The `Idempotency-Key` check is on the header name, case-insensitive. The client does not assume a server understands idempotency from any other signal.
- Retries log at `warn` with the attempt number, status or error kind, and the delay. They never log headers or bodies.
- When attempts run out, or the budget or breaker stops a retry, the last failure is returned. `HttpError::CircuitOpen` is returned only when no attempt was sent, so it never hides an attempt whose outcome is unknown (see "Circuit breaker").

### Retry budget

One budget per `HttpClient`, shared by every request through it and its clones. Retries are allowed only while the number of retries stays within a fixed fraction of recent requests, plus a small floor so a quiet client can still retry. The floor is a refill of `budget_min_retries_per_second` retries per second (default 1.0, in `RetryPolicy`), added to the balance over time up to the capacity, so a client that makes few calls recovers after an outage. First attempts never draw on the budget. When the budget is empty a failed request is not retried and returns its last failure. Each denied retry logs at `warn`.

## Circuit breaker

One breaker per `HttpClient`, shared by every request through it and its clones.

- **Closed:** requests flow. Consecutive failures are counted per call, after its retries: a call that fails every attempt is one failure, so the threshold does not shift with `max_attempts`. A call is a failure if its final error counts, or if any attempt failed in a way that counts (a keyed retry after a timeout can meet a `409`, which must not reset the count while the server is slow). A success after earlier failures resets it. Connection errors, timeouts, and 500, 502, 503 and 504 count as failures. Other 4xx, 429 and `ResponseTooLarge` are not counted, since the server answered, and any such answer or a success resets the count. An invalid request was never sent and changes nothing.
- **Open:** after the failure threshold is reached, every request fails immediately with `HttpError::CircuitOpen` without touching the network, for the open duration.
- **Half-open:** after the open duration, one probe call is let through. The probe makes a single attempt, so the breaker learns whether the server is back from one request and a server that is still down is not hit with a whole retried call. If it succeeds the breaker closes. If it fails the breaker opens again for another full open duration. Other requests arriving during the probe get `CircuitOpen`. A probe that ends without a verdict (its call was cancelled, or the request was invalid and never sent) hands the probe slot back, so the next request probes immediately; it neither closes the breaker nor reopens it for another open duration.
- The breaker admits a call once, before its first attempt; `CircuitOpen` is returned only then, when nothing was sent. Before each retry the call checks, without consuming anything, that the breaker still admits it. If another call opened the breaker meanwhile, the retries stop and the last attempt's failure is returned, not `CircuitOpen`: an attempt was sent, and its outcome (for example a timeout, outcome unknown) must not be hidden.
- State changes log at `warn` (opened) and `info` (closed), with no request details.
- `CircuitBreakerPolicy` holds the failure threshold (consecutive failed calls) and the open duration.

## Connection pool

`PoolPolicy` exposes what `reqwest` allows and the builder passes on: the connect timeout (separate from the per-attempt timeout), idle connection timeout, maximum idle connections per host, and TCP keepalive. Defaults are the builder's call; they must be finite so a dead server cannot hold a connection forever.

## Migrating `ResendEmailSender`

- Its constructor takes an `HttpClient`, the `From` address and the app base URL. It no longer holds the API key, API base URL or timeout, and no longer builds a `reqwest::Client`.
- `application.rs` builds the `HttpClient` from `email.resend` settings (`base_url`, `api_key` as `Bearer`, `timeout_milliseconds` as both `timeout` and `total_timeout`, so the setting keeps its old meaning: it bounds the whole send) and passes it in, using the default retry, breaker and pool policies. The `email.resend` YAML shape is unchanged.
- It sends one `Idempotency-Key` per `send_confirmation_request` call, a fresh UUID, so a retried request cannot send the email twice.
- A 2xx whose body is over the size limit (`ResponseTooLarge`) is treated as sent, with a warning. The sender never reads the body, and failing the send would make the subscriber try again and get a second email under a fresh key.
- The key must be unique per send, not derived from the subscriber or token. Resend remembers keys for 24 hours, and a derived key would make a legitimate re-send within that window silently do nothing.

## Known concern, for later work

The confirmation email is currently sent inside the subscribe request. Retries and the idempotency key stop `HttpClient` from sending duplicates, but one gap remains and is accepted for now.

Resend answers a retry of a key that is still being processed with a `409` (`concurrent_idempotent_requests`). Because `409` is not retried, a request that times out on our side while Resend is still working can end in a failed `subscribe` even though the email was or will be sent. The subscriber may then subscribe again, which sends a second confirmation email with a fresh key. The same shape of problem applies to any slow or unavailable email server, since the subscriber waits on it.

The planned fix, still a work in progress, takes email delivery out of the request path. `subscribe` writes a message to an `outbox` table in the same transaction as the subscription, and a worker (a relay) delivers it to the email API. This is a separate later change and is not part of this work. When it lands, the `409` decision and the request-path timeouts should be revisited.

## Testing

Through the interface, using wiremock (already a dev-dependency), in a `#[cfg(test)]` module next to `HttpClient`:

- Each auth scheme puts the right header on the wire, and a per-request header does not override auth.
- Each of the five methods sends the right method, path and JSON body.
- Timeout produces `HttpError::Timeout`; non-2xx produces `Status`; a bad response body produces `Decode`.
- Every row of the retry table, for one method of each group: `GET` retries on 500. `POST` with no key does not retry on 500, 503 or timeout, but does retry on 429 and connection errors. `POST` with a key retries on 500, 503 and timeout. `PATCH` follows `POST`, and `PUT` and `DELETE` follow `GET`. `409` is never retried.
- `Retry-After` within the maximum delay is waited exactly, and a longer one stops the retries; attempts stop at the maximum, and non-retryable 4xx is not retried.
- The total timeout cuts an attempt to the time left and stops a retry whose wait would pass it; without one, only each attempt is bounded.
- The response size cap: a 2xx over `max_response_bytes` is `ResponseTooLarge`, and only the first 512 bytes of an error body are read.
- The retry budget: with a small budget, retries stop once it is spent, and the budget is shared across clones and concurrent requests.
- The circuit breaker: it opens after the threshold of failed calls (a call that fails all its attempts counts once), a retrying call stops when another call opens it, `CircuitOpen` is returned without a request reaching the server, a half-open probe closes it on success and reopens it on failure, and 429 and other 4xx do not count. Clones share the state.
- The pool policy builds a client with non-default values.
- `Debug` of a client with each auth scheme does not contain the secret.

The existing Resend sender tests are adapted to the new constructor and must otherwise keep passing, plus one new test that the request carries an `Idempotency-Key`. No integration test is needed, since nothing here touches Postgres. `make ci.check` must pass.

## Decisions made by the designer (to check while reading)

- Builder construction instead of extending `HttpClient::new(base_url, timeout)`.
- `RequestOptions` and `with_idempotency_key` as the header API, so callers never import `reqwest`.
- `HttpResponse` with `json::<T>()` rather than a typed `post<T>` return.
- `PUT` and `DELETE` retry like `GET`, and `PATCH` like `POST`, following HTTP semantics.
- `HttpError::Status` keeps the response body out of `Display`/`Debug` (personal data stays out of logs), with a 512-byte truncation for the field.
- A per-attempt timeout, plus an optional total deadline across retries. The Resend client sets both to `timeout_milliseconds`, so adding retries did not change what that setting bounds.
- Circuit breaker: consecutive-failure counting, counted per call after its retries (counting per attempt would let about two failed calls open a threshold of 5 with 3 attempts each, and tie the threshold to `max_attempts`), with 429 and other 4xx not counted, a single half-open probe, and `CircuitOpen` as a new error. Default threshold and open duration (for example 5 failures and 30 s) are the builder's call.
- Retry budget: a fraction of recent requests plus a small floor, shared per client. The floor is a time-based refill of `budget_min_retries_per_second` retries per second (default 1.0), so a quiet client is not starved after a burst of failures. Exact ratio and capacity are the builder's call.
- Breaker and budget are on by default with default policies, for every `HttpClient`.
- The pool exposes connect timeout, idle timeout, maximum idle per host and TCP keepalive.
- `RetryPolicy::default()`, `CircuitBreakerPolicy::default()` and `PoolPolicy::default()` are used by `application.rs` for now; no new YAML settings until the generic email server arrives. Sensible defaults are the builder's call (for example 3 attempts, 100 ms base, 2 s cap for retries), kept small because the email send is on the request path.
- A `Retry-After` longer than the policy's maximum delay stops the retries, rather than retrying early.
- A fresh UUID per send as the Resend idempotency key.
- `409` is not retried, deliberately and for now (see "Known concern, for later work"). The earlier recommendation to retry it when a key is present was not taken, because the outbox work removes the need.
- `rand` moves from a dev-dependency to a regular dependency for backoff jitter, unless the builder finds a lighter way.
- Within `src/lib/infra/clients/http`, the builder may split the code into several files (auth, retry, breaker, pool, error) as it sees fit.
