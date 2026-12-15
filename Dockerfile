FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p api

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 coddy
COPY --from=build /src/target/release/api /usr/local/bin/coddy-backend
USER coddy
EXPOSE 3000
ENTRYPOINT ["coddy-backend"]
