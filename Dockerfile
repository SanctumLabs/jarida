# syntax=docker/dockerfile:1

# Multi-stage build for the jarida-service server.
#
#   chef     -> base with the Rust toolchain and cargo-chef
#   planner  -> computes a dependency "recipe" from the manifests only
#   builder  -> compiles dependencies from the recipe (cached layer), then the app
#   runtime  -> distroless image holding the binary and its configuration, running as non-root
#
# Dependencies only rebuild when Cargo.toml / Cargo.lock change, not on every source edit.
#
# Keep RUST_VERSION in step with the toolchain used by the CI jobs (.github/workflows/ci.yml,
# .gitlab-ci.yml). Both must be an existing tag of the cargo-chef image.

ARG RUST_VERSION=1.97
ARG CHEF_VERSION=0.1.78
ARG DEBIAN_VERSION=bookworm
# Distroless names its images by Debian number, not codename. bookworm = debian12.
ARG DISTROLESS_VARIANT=cc-debian12

FROM lukemathwalker/cargo-chef:${CHEF_VERSION}-rust-${RUST_VERSION}-slim-${DEBIAN_VERSION} AS chef
WORKDIR /app

# ---------------------------------------------------------------------------------------------
FROM chef AS planner
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo chef prepare --recipe-path recipe.json

# ---------------------------------------------------------------------------------------------
FROM chef AS builder

# sqlx's native-tls backend links the system OpenSSL through openssl-sys, which needs pkg-config and
# the libssl-dev headers to build. The runtime image provides the matching libssl3 shared library.
# Unpinned on purpose (DL3008): this stage is discarded, and pinned Debian versions break on point releases.
# hadolint ignore=DL3008
RUN --mount=type=cache,target=/var/cache/apt,sharing=locked \
    --mount=type=cache,target=/var/lib/apt,sharing=locked \
    rm -f /etc/apt/apt.conf.d/docker-clean \
    && apt-get update \
    && apt-get install -y --no-install-recommends make perl pkg-config libssl-dev

# Smaller binary. Set here rather than in Cargo.toml so local release builds stay unchanged.
ENV CARGO_PROFILE_RELEASE_STRIP=symbols

COPY --from=planner /app/recipe.json recipe.json
# Cached unless the dependency set changes.
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/usr/local/cargo/git,sharing=locked \
    cargo chef cook --release --locked --recipe-path recipe.json

# sqlx checks `query!` SQL at compile time. There is no database here, so it reads the query
# metadata committed in .sqlx/ instead (refresh it with `make db.prepare`).
ENV SQLX_OFFLINE=true

COPY Cargo.toml Cargo.lock ./
COPY .sqlx ./.sqlx
COPY src ./src
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/usr/local/cargo/git,sharing=locked \
    cargo build --release --locked --bin jarida_server

# ---------------------------------------------------------------------------------------------
# cc-debian12 carries glibc, libgcc and CA certificates and nothing else (no shell, no package
# manager). It must match the Debian release of the builder above, or the binary can reference a
# newer glibc than the runtime has. The :nonroot tag runs as uid/gid 65532.
FROM gcr.io/distroless/${DISTROLESS_VARIANT}:nonroot AS runtime

# The server reads configuration/base.yaml and configuration/<APP_ENVIRONMENT>.yaml relative to
# its working directory, then APP_* environment variables (e.g. APP_DATABASE__HOST).
# The log level comes from `telemetry.level` (APP_TELEMETRY__LEVEL). RUST_LOG, when set at run
# time, replaces it entirely, and any target it doesn't name (actix, sqlx, the request spans) is
# then dropped, so it is left unset here.
WORKDIR /app
COPY configuration ./configuration
COPY --from=builder /app/target/release/jarida_server /usr/local/bin/jarida_server

ENV APP_ENVIRONMENT=production \
    APP_APPLICATION__PORT=8080

EXPOSE 8080

ENTRYPOINT ["/usr/local/bin/jarida_server"]
