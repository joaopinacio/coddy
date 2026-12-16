FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p api -p runner -p cursor-guard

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

FROM debian:bookworm-slim AS cursor-agent
ARG CURSOR_AGENT_VERSION=2026.12.04-3564be9
ARG CURSOR_AGENT_SHA256_AMD64=49a6a2d2c1aa87ad1156d1e639bdefc679c698e90191f7ef591803824063bc68
ARG CURSOR_AGENT_SHA256_ARM64=53792978c23e6fdd50f7153908a3e0a4afa41d861026c16fd745959eaaf5ee44
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/*
RUN set -eu; \
    case "$(uname -m)" in \
        x86_64) arch=x64; sum="$CURSOR_AGENT_SHA256_AMD64" ;; \
        aarch64) arch=arm64; sum="$CURSOR_AGENT_SHA256_ARM64" ;; \
        *) echo "unsupported architecture $(uname -m)" >&2; exit 1 ;; \
    esac; \
    curl -fsSL -o /tmp/agent.tar.gz \
        "https://downloads.cursor.com/lab/$CURSOR_AGENT_VERSION/linux/$arch/agent-cli-package.tar.gz"; \
    echo "$sum  /tmp/agent.tar.gz" | sha256sum -c -; \
    mkdir /opt/cursor-agent; \
    tar -xzf /tmp/agent.tar.gz --strip-components=1 -C /opt/cursor-agent; \
    cd /opt/cursor-agent; \
    rm -f cursor-agent-sea cursor-agent-worker-sea crepectl ./*.mp4; \
    chown -R root:root /opt/cursor-agent; \
    chmod -R go-w /opt/cursor-agent

FROM debian:bookworm-slim AS runner
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10002 --no-create-home coddy-runner \
    && mkdir -p /var/lib/coddy/snapshots \
    && chown 10001:10001 /var/lib/coddy/snapshots
ENV CODDY_SNAPSHOT_DIR=/var/lib/coddy/snapshots
COPY --from=claude-code /claude /usr/local/bin/claude
COPY --from=cursor-agent /opt/cursor-agent /opt/cursor-agent
RUN ln -s /opt/cursor-agent/cursor-agent /usr/local/bin/cursor-agent
COPY --from=build /src/target/release/runner /usr/local/bin/coddy-runner
COPY --from=build --chmod=0755 /src/target/release/coddy-cursor-guard /usr/local/bin/coddy-cursor-guard
RUN mkdir -m 0755 /etc/cursor
COPY --chmod=0644 crates/cursor-guard/hooks.json /etc/cursor/hooks.json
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
