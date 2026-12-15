FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p api -p runner

FROM debian:bookworm-slim AS runner
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10002 --no-create-home coddy-runner \
    && mkdir -p /var/lib/coddy/snapshots \
    && chown 10001:10001 /var/lib/coddy/snapshots
ENV CODDY_SNAPSHOT_DIR=/var/lib/coddy/snapshots
COPY --from=build /src/target/release/runner /usr/local/bin/coddy-runner
USER coddy-runner
ENTRYPOINT ["coddy-runner"]

FROM debian:bookworm-slim AS backend
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates git \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 coddy \
    && mkdir -p /var/lib/coddy/repos /var/lib/coddy/snapshots \
    && chown coddy:coddy /var/lib/coddy/repos /var/lib/coddy/snapshots
ENV CODDY_REPO_CACHE_DIR=/var/lib/coddy/repos
ENV CODDY_SNAPSHOT_DIR=/var/lib/coddy/snapshots
COPY --from=build /src/target/release/api /usr/local/bin/coddy-backend
USER coddy
EXPOSE 3000
ENTRYPOINT ["coddy-backend"]
