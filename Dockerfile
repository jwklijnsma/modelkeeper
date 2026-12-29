# syntax=docker/dockerfile:1
# Two images from one build:
#   --target registry   modelkeeper-registry: what Ollama talks to
#   --target panel      modelkeeper: the web GUI (Laravel for Rust)
# arm64 is cross-compiled on the build machine, which is many times faster than emulation.

FROM --platform=$BUILDPLATFORM rust:1-bookworm AS build
ARG TARGETARCH
WORKDIR /src
RUN case "$TARGETARCH" in \
      amd64) echo x86_64-unknown-linux-gnu > /target ;; \
      arm64) echo aarch64-unknown-linux-gnu > /target ;; \
      *) echo "unsupported: $TARGETARCH" >&2; exit 1 ;; \
    esac \
 && packages="cmake" \
 && if [ "$TARGETARCH" = arm64 ] && [ "$(uname -m)" = x86_64 ]; then \
      packages="$packages gcc-aarch64-linux-gnu g++-aarch64-linux-gnu libc6-dev-arm64-cross"; \
    elif [ "$TARGETARCH" = amd64 ] && [ "$(uname -m)" = aarch64 ]; then \
      packages="$packages gcc-x86-64-linux-gnu g++-x86-64-linux-gnu libc6-dev-amd64-cross"; \
    fi \
 && apt-get update && apt-get install -y --no-install-recommends $packages && rm -rf /var/lib/apt/lists/* \
 && rustup target add "$(cat /target)"
ENV CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc \
    CC_aarch64_unknown_linux_gnu=aarch64-linux-gnu-gcc \
    CXX_aarch64_unknown_linux_gnu=aarch64-linux-gnu-g++ \
    CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=x86_64-linux-gnu-gcc \
    CC_x86_64_unknown_linux_gnu=x86_64-linux-gnu-gcc \
    CXX_x86_64_unknown_linux_gnu=x86_64-linux-gnu-g++

# The dependencies in a layer of their own: they take minutes and seldom change.
COPY Cargo.toml Cargo.lock ./
COPY registry/Cargo.toml registry/
RUN mkdir -p src registry/src \
 && echo 'fn main() {}' | tee src/main.rs registry/src/main.rs > /dev/null \
 && touch src/lib.rs registry/src/lib.rs \
 && cargo build --release --locked --workspace --target "$(cat /target)"

COPY . .
ARG APP_VERSION=dev
# Newer than the placeholders above, or cargo would keep those.
RUN find src registry/src database build.rs -type f -exec touch {} + \
 && APP_VERSION="$APP_VERSION" cargo build --release --locked --workspace --target "$(cat /target)" \
 && mkdir -p /out/data \
 && cp "target/$(cat /target)/release/modelkeeper" "target/$(cat /target)/release/modelkeeper-registry" /out/


FROM gcr.io/distroless/cc-debian12:nonroot AS registry
ARG APP_VERSION=dev
LABEL org.opencontainers.image.title="modelkeeper-registry" \
      org.opencontainers.image.description="Registry and pull-through cache for Ollama models" \
      org.opencontainers.image.source="https://github.com/jwklijnsma/modelkeeper" \
      org.opencontainers.image.licenses="MIT" \
      org.opencontainers.image.version="${APP_VERSION}"
COPY --from=build --chown=65532:65532 /out/data /data
COPY --from=build /out/modelkeeper-registry /usr/local/bin/modelkeeper-registry
USER 65532:65532
VOLUME ["/data"]
EXPOSE 5000 5001
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s CMD ["/usr/local/bin/modelkeeper-registry", "healthcheck"]
ENTRYPOINT ["/usr/local/bin/modelkeeper-registry"]


FROM debian:bookworm-slim AS panel
ARG APP_VERSION=dev
LABEL org.opencontainers.image.title="modelkeeper" \
      org.opencontainers.image.description="Web GUI of modelkeeper, the registry for Ollama models" \
      org.opencontainers.image.source="https://github.com/jwklijnsma/modelkeeper" \
      org.opencontainers.image.licenses="MIT" \
      org.opencontainers.image.version="${APP_VERSION}"
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/* \
 && useradd --uid 65532 --user-group --no-create-home --shell /usr/sbin/nologin app
WORKDIR /app
COPY public public
COPY resources/views resources/views
COPY --from=build /out/modelkeeper /usr/local/bin/modelkeeper
COPY --chmod=0755 docker/entrypoint.sh /usr/local/bin/modelkeeper-entrypoint
COPY --from=build --chown=65532:65532 /out/data /data

# Everything the application writes goes to /data (database, app key), so the image itself can
# be mounted read-only.
ENV APP_NAME=Modelkeeper \
    APP_ENV=production \
    APP_DEBUG=false \
    DB_CONNECTION=sqlite \
    DATABASE_URL=sqlite:///data/database.sqlite?mode=rwc&journal_mode=wal&synchronous=normal&busy_timeout=5000 \
    SESSION_DRIVER=database \
    CACHE_STORE=database \
    LOG_CHANNEL=stderr \
    SERVER_HOST=0.0.0.0 \
    SERVER_PORT=8080
USER 65532:65532
VOLUME ["/data"]
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --start-period=30s CMD ["modelkeeper-entrypoint", "healthcheck"]
ENTRYPOINT ["modelkeeper-entrypoint"]
CMD ["serve"]
