# coddy-backend

Backend of Coddy, an autonomous code review platform. It watches GitHub repositories, reviews each new pull request head with an AI agent, validates the findings and stores the review. It has no UI, only an HTTP API.

## Status

MVP, in shadow mode. Coddy only reads from GitHub and never posts a review or comment: `shadow` is always `true`, enforced by a database constraint, and the review crates have no GitHub client.

Built: GitHub sign-in (device flow), repository selection, polling of open pull requests, repository cache, review snapshots, isolated runners behind an egress proxy, Claude Code and Cursor providers, stored reviews with validated findings, read API.

Not built: publishing reviews to GitHub, verifier agents, incremental reviews, forks, cost limits, webhooks, a UI, one account per user (one GitHub account per backend).

Real reviews need a provider credential (see Providers). Without one the default `fake` provider runs, and every review ends `inconclusive` with `invalid_output`.

## Quick start

Needs Docker with Compose v2, `curl` and `openssl`.

```sh
cp .env.example .env
```

In `.env`, set `CODDY_API_TOKEN`, `CODDY_RUNNER_TOKEN` and `CODDY_SECRET_KEY`. Generate each with `openssl rand -hex 32`. The two tokens must differ. Then:

```sh
docker compose up --build
curl localhost:3000/health
```

The health check answers `{"status":"up"}`. The stack is the database, the backend, two runners and the egress proxy. The API listens on `127.0.0.1:3000` only. Every route except `/health` needs `Authorization: Bearer <CODDY_API_TOKEN>`.

## Sign in to GitHub and pick a repository

Coddy uses the GitHub device flow. The token stays on your server, encrypted in the database.

```sh
curl -X POST -H "Authorization: Bearer $CODDY_API_TOKEN" localhost:3000/auth/github/login
```

Open the returned `verification_uri`, enter the `user_code` within 15 minutes and authorize. `GET /auth/github` then answers `connected`. Then list and select repositories:

```sh
curl -H "Authorization: Bearer $CODDY_API_TOKEN" localhost:3000/repositories/available
curl -X PUT -H "Authorization: Bearer $CODDY_API_TOKEN" localhost:3000/repositories/OWNER/NAME
```

Every minute (`CODDY_POLL_INTERVAL_SECS`) Coddy polls each selected repository. A pull request that is open, not a draft and from a branch of the same repository gets one review per head SHA. A new commit gets a new review. Polling without a change gets none. Drafts, closed pull requests and forks are stored and never reviewed.

## Providers

Reviews run in the runner containers. Pick the provider in `.env`.

Claude Code, with your subscription:

```sh
claude setup-token   # prints a long-lived token
```

```sh
CODDY_RUNNER_PROVIDER=claude
CLAUDE_CODE_OAUTH_TOKEN=...   # or ANTHROPIC_API_KEY=..., never both
```

Cursor, with your subscription. Sign in on your machine with the file credential store, keep the file private and start Compose with the Cursor override:

```sh
AGENT_CLI_CREDENTIAL_STORE=file cursor-agent login
CODDY_CURSOR_AUTH_FILE=/absolute/path/to/auth.json \
  docker compose -f compose.yaml -f compose.cursor.yaml up --build
```

`auth.json` is `~/.cursor/auth.json` on macOS and `~/.config/cursor/auth.json` on Linux. It must be readable by uid 10002. Browser sign-ins expire: run the login again when reviews end with `auth_failed`. `CODDY_REVIEW_PROVIDER` (`claude` or `cursor`) picks the provider of new reviews. `CODDY_RUNNER_PROVIDER` lists the providers a runner serves (`fake`, `auto`, or `claude`, `cursor`, `claude,cursor`). A runner refuses to start when a listed provider has no credential.

Using a subscription token for an automated service is a gray area in the Claude Code and Cursor terms. Use your own account for your own repositories, and use `ANTHROPIC_API_KEY` for anything shared.

## API

All routes except `/health` need the bearer token. Errors are JSON problems such as `{"code":"review_not_found"}`.

| Route | Purpose |
| --- | --- |
| `GET /health` | Liveness and database check, no token |
| `POST /auth/github/login` | Start the device flow |
| `GET /auth/github` | `disconnected`, `pending`, `connected` or `reauthentication_required` |
| `DELETE /auth/github` | Forget the stored credentials |
| `GET /repositories/available` | Repositories the account can read, each with `monitored`. `404 github_not_connected` before sign-in |
| `PUT /repositories/{owner}/{name}` | Monitor a repository and queue its clone. Safe to repeat |
| `DELETE /repositories/{owner}/{name}` | Stop monitoring. Existing reviews stay |
| `GET /repositories/{owner}/{name}/pulls` | Stored pull requests with the `latest_review` of the current head |
| `GET /reviews` | Reviews, newest first. Filters `repository` (`owner/name`), `pull`, `before`, `limit` (1 to 100, default 20). Answers `{"items": [...], "next_before": 41}` |
| `GET /reviews/{id}` | One review: `base_sha`, `head_sha`, `merge_base`, `status` (`queued`, `running`, `completed`, `inconclusive`), `inconclusive_reason`, `findings` (`file`, `line`, `end_line`, `severity`, `title`, `explanation`, `evidence`, `suggestion`) and `rounds` with token usage and cost |

A finding is stored only when its file is changed and not deleted, its line sits inside a diff hunk on the new side and its evidence is quoted by the cited lines. Anything else is dropped and counted. At most 20 findings per review. Inconclusive is never shown as a clean review.

## Architecture

One Rust workspace under `crates/`. Each feature has a core crate with its types and ports, and adapter crates (`-http`, `-postgres`, `-github`, `-git`, `-claude`, `-cursor`). Only `api` wires them. Other binaries: `runner` and `cursor-guard` (the Cursor tool guard).

Flow: a poll job lists pull requests, a review job freezes the pull request into a read-only snapshot (the tree is never checked out), queues an agent task and returns. A reconciler stores the validated result. Runners pull tasks over HTTP, run the provider CLI inside the snapshot with read-only tools and report back. Jobs and tasks live in Postgres, so a restart loses nothing.

Isolation, checked by `scripts/verify-isolation.sh`:

| Network | Internal | Members |
| --- | --- | --- |
| `db_net` | yes | `db`, `backend` |
| `runner_net` | yes | `backend`, `runner`, `egress-proxy` |
| `egress_net` | no | `backend`, `egress-proxy` |

Runners cannot reach the database, GitHub or the internet. Their only way out is `egress-proxy` (Squid), which allows `CONNECT` on port 443 to the hosts in `proxy/allowlist.txt` and nothing else. Runners run as non-root with `cap_drop: ALL`, a read-only root, no Docker socket and a read-only snapshot volume. Their runner API (`CODDY_RUNNER_ADDRESS`, port 3001) is not published and needs `CODDY_RUNNER_TOKEN`.

## Configuration

Set these in `.env`. Compose passes them to the containers, except the runner variables listed below the table. Optional ones are in `.env.example`, commented out.

| Variable | Default | Purpose |
| --- | --- | --- |
| `CODDY_API_TOKEN` | required | Bearer token of the API, 32 characters or more |
| `CODDY_RUNNER_TOKEN` | required | Token of the runner API and the runners, 32 characters or more, differs from the API token |
| `CODDY_SECRET_KEY` | required | 64 hex characters, encrypts stored credentials |
| `DATABASE_URL` | required | Postgres URL. Compose sets it for the backend. `.env` value is for host tools such as `cargo test` |
| `ADDRESS` | `0.0.0.0:3000` | API listen address |
| `LOG_FILTER` | `info` | `tracing` filter |
| `CODDY_GITHUB_CLIENT_ID` | the Coddy OAuth app | Use your own GitHub OAuth app |
| `CODDY_REPO_CACHE_DIR` | `repo-cache`, `/var/lib/coddy/repos` in the image | Bare clones |
| `CODDY_SNAPSHOT_DIR` | `snapshots`, `/var/lib/coddy/snapshots` in the image | Review snapshots |
| `CODDY_WORKER_CONCURRENCY` | `2` | Background jobs at once |
| `CODDY_GIT_TIMEOUT_SECS` | `600` | Longest clone, fetch or snapshot build |
| `CODDY_POLL_INTERVAL_SECS` | `60` | Seconds between polls |
| `CODDY_SNAPSHOT_MAX_AGE_SECS` | `86400` | Snapshots older than this are removed at startup |
| `CODDY_SNAPSHOT_MAX_FILES` | `50000` | Most files in a snapshot |
| `CODDY_SNAPSHOT_MAX_BYTES` | `268435456` | Most file bytes in a snapshot |
| `CODDY_RUNNER_ADDRESS` | `0.0.0.0:3001` | Runner API listen address |
| `CODDY_TASK_LEASE_SECS` | `60` | Lease of a claimed task |
| `CODDY_REVIEW_PROVIDER` | `claude` (`cursor` with `compose.cursor.yaml`) | Provider of new reviews |
| `CODDY_REVIEW_AGENT_DEADLINE_SECS` | `600` | Time an agent task has to finish |
| `CODDY_REVIEW_MAX_ATTEMPTS` | `3` | Most attempts per review for failures that can pass |
| `CODDY_REVIEW_RETRY_BACKOFF_SECS` | `30` | Wait before the second attempt, doubles after |
| `CODDY_REVIEW_RECONCILE_INTERVAL_SECS` | `5` | Seconds between passes that finish reviews |
| `CODDY_REVIEW_STUCK_AFTER_SECS` | `1800` | A `queued` review with no job after this long becomes `inconclusive` (`internal_error`) |
| `CODDY_RUNNER_REPLICAS` | `2` | Compose only: runner containers |
| `CODDY_RUNNER_PROVIDER` | `fake` (`auto` with `compose.cursor.yaml`) | Providers a runner serves |
| `CODDY_FAKE_BEHAVIOR` | `ok` | Fake provider: `ok`, `slow`, `crash`, `finder`, `finder-fabricated`, `finder-invalid`. `finder` stores one finding without a credential |
| `CLAUDE_CODE_OAUTH_TOKEN` | none | Claude credential from `claude setup-token` |
| `ANTHROPIC_API_KEY` | none | Claude credential from the Console. Not with the token |
| `CODDY_CLAUDE_MODEL` | CLI default | `--model` |
| `CODDY_CLAUDE_MAX_TURNS` | `30` | `--max-turns` |
| `CODDY_CURSOR_AUTH_FILE` | none | Host path of the Cursor `auth.json`, used by `compose.cursor.yaml` |
| `CODDY_CURSOR_MODEL` | CLI default | `--model` |
| `CODDY_CURSOR_MODE` | `ask` | `ask`, `plan` or `agent` |

Runner variables: `CODDY_BACKEND_URL` is required, Compose sets it to `http://backend:3001`. Compose does not pass these, and they are rarely needed: `CODDY_RUNNER_ID` (hostname), `CODDY_RUNNER_POLL_INTERVAL_SECS` (`2`), `CODDY_RUNNER_MAX_OUTPUT_BYTES` (`1048576`), `CODDY_CLAUDE_BIN` (`/usr/local/bin/claude`), `CODDY_CLAUDE_WORK_DIR` (`/tmp`), `CODDY_CURSOR_BIN` (`/usr/local/bin/cursor-agent`), `CODDY_CURSOR_HOOKS_FILE` (`/etc/cursor/hooks.json`), `CODDY_CURSOR_WORK_DIR` (`/tmp`), `CODDY_CURSOR_MAX_STREAM_BYTES` (`33554432`).

## Checks

With a filled `.env` (Compose needs the three secrets even to start only the database):

```sh
docker compose up -d db
export DATABASE_URL=postgres://coddy:coddy@localhost:5432/coddy
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
cargo deny --all-features check
scripts/verify-isolation.sh
```

The tests need `git` and `sh` on the `PATH`. `cargo deny` needs `cargo-deny`. `scripts/verify-isolation.sh` starts its own throwaway stack with random secrets and a fake upstream, runs the isolation checks with `docker exec` on every runner, prints `PASS` or `FAIL` per check and removes what it created. It publishes ports 3000 and 5432 on `127.0.0.1` like the main stack, so run `docker compose down` first.
