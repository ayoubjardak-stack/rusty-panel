# syntax=docker/dockerfile:1
# Rusty Panel: build the Rust binary, then run it on a Java 25 image that can also run Bedrock.
# Bots: Python and the build tools come with the image; Node.js, Rust and Go are downloaded by the
# panel when a bot needs them.
# Other Java versions (8, 11, 17, 21) are downloaded by the panel when a server needs them.
FROM rust:1-slim-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY web ./web
COPY docs ./docs
COPY examples ./examples
# Downloaded crates and compiled parts are kept between builds (cache mounts), so an update
# only compiles Rusty Panel itself instead of every library again.
# The optional "ca" secret is only for building behind a company proxy; normal builds skip it.
RUN --mount=type=secret,id=ca,required=false \
    --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    if [ -f /run/secrets/ca ]; then export CARGO_HTTP_CAINFO=/run/secrets/ca; fi; \
    cargo build --release --locked && cp target/release/rusty-panel /rusty-panel

FROM eclipse-temurin:25-jre
# curl brings libcurl, which the Bedrock Dedicated Server needs. tini forwards stop signals.
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl tini unzip \
      python3 python3-venv python3-dev git gcc g++ make libc6-dev pkg-config libssl-dev \
 && rm -rf /var/lib/apt/lists/*
COPY --from=build /rusty-panel /usr/local/bin/rusty-panel
# The panel and its servers run as this user, not root (see docker-entrypoint.sh).
RUN useradd --uid 1001 --user-group --home-dir /data --no-create-home --shell /usr/sbin/nologin rusty
COPY docker-entrypoint.sh /usr/local/bin/docker-entrypoint.sh
# A copy checked out on Windows can have Windows line endings, which Linux can't run.
RUN sed -i 's/\r$//' /usr/local/bin/docker-entrypoint.sh && chmod 755 /usr/local/bin/docker-entrypoint.sh
# The port ranges match EXPOSE and the README's CasaOS rows; change them if you map others.
ENV RUSTY_DATA=/data \
    RUSTY_PORT=8000 \
    RUSTY_JAVA_PORTS=25500-25600 \
    RUSTY_BEDROCK_PORTS=19132-19232 \
    RUSTY_EXTRA_PORTS=8100-8150
VOLUME /data
WORKDIR /data
# Panel, Java servers (TCP), Bedrock servers (UDP, and TCP for newer ones), web maps
EXPOSE 8000 25500-25600 19132-19232/udp 19132-19232 8100-8150
HEALTHCHECK --interval=30s --timeout=5s --start-period=10m --retries=5 CMD curl -fsk https://localhost:${RUSTY_PORT:-8000}/healthz || curl -fs http://localhost:${RUSTY_PORT:-8000}/healthz || exit 1
ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/docker-entrypoint.sh"]
