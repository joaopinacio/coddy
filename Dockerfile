FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p api -p runner

FROM debian:bookworm-slim AS claude-code
ARG CLAUDE_CODE_VERSION=2.1.339
ARG CLAUDE_CODE_SHA256_AMD64=d75a18d2410ad9e4975803acf90135def745fa25a676baf84387265e82254bfe
ARG CLAUDE_CODE_SHA256_ARM64=6816b863877869ff48bb0cbe13f6a818696778306bebf698cd8d36e6cdabc903
ENV HOME=/opt/claude-install
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/*
RUN set -eu; \
    mkdir -p "$HOME"; \
    curl -fsSL https://claude.ai/install.sh -o /tmp/install.sh; \
    bash /tmp/install.sh "$CLAUDE_CODE_VERSION"; \
    case "$(uname -m)" in \
        x86_64) sum="$CLAUDE_CODE_SHA256_AMD64" ;; \
        aarch64) sum="$CLAUDE_CODE_SHA256_ARM64" ;; \
        *) echo "unsupported architecture $(uname -m)" >&2; exit 1 ;; \
    esac; \
    binary="$HOME/.local/share/claude/versions/$CLAUDE_CODE_VERSION"; \
    echo "$sum  $binary" | sha256sum -c -; \
    install -m 0755 "$binary" /claude

FROM debian:bookworm-slim AS runner
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10002 --no-create-home coddy-runner \
    && mkdir -p /var/lib/coddy/snapshots \
    && chown 10001:10001 /var/lib/coddy/snapshots
ENV CODDY_SNAPSHOT_DIR=/var/lib/coddy/snapshots
COPY --from=claude-code /claude /usr/local/bin/claude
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
