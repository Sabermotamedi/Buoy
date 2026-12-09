# ---- build: static musl binary ----
FROM rust:1-alpine AS build
RUN apk add --no-cache musl-dev
WORKDIR /src

# Cache dependencies separately from the source.
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs && cargo build --release && rm -rf src

COPY src ./src
RUN touch src/main.rs && cargo build --release

# ---- runtime: just the binary (TLS roots and time zones are compiled in) ----
FROM scratch
ARG VERSION=dev
LABEL org.opencontainers.image.title="Buoy" \
      org.opencontainers.image.description="A tiny beacon for your servers: website checks, alerts, server and container monitoring with a terminal UI" \
      org.opencontainers.image.source="https://github.com/Sabermotamedi/Buoy" \
      org.opencontainers.image.licenses="MIT" \
      org.opencontainers.image.version="${VERSION}"

COPY --from=build /src/target/release/buoy /usr/local/bin/buoy

# Config file is optional (everything can be set with env vars).
# Server monitoring turns itself on when the host's /proc is mounted at /host/proc.
ENV BUOY_CONFIG=/config/buoy.json \
    App__DataDir=/data \
    Monitoring__HostProcPath=/host/proc \
    Monitoring__HostRootPath=/host/root
WORKDIR /data
VOLUME /data
ENTRYPOINT ["/usr/local/bin/buoy"]
