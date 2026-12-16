# coddy-backend

Backend of Coddy, an autonomous code review platform.

It watches GitHub repositories, reviews pull requests with AI agents, validates each finding and publishes the review to GitHub. It runs on its own, without any UI.

## Stack

Rust, axum, sqlx, PostgreSQL, Docker Compose.

## Run

```sh
cp .env.example .env
```

Set `CODDY_API_TOKEN`, `CODDY_RUNNER_TOKEN` and `CODDY_SECRET_KEY` in `.env`. Generate each with `openssl rand -hex 32`. The two tokens must differ. Then:

```sh
docker compose up --build
curl localhost:3000/health
```

Every route except `/health` needs `Authorization: Bearer <CODDY_API_TOKEN>`. This starts the database, the backend, two runners and the egress proxy.

## Sign in to GitHub

Coddy signs in with the GitHub device flow. No OAuth app to register. The token stays on your server, encrypted in the database.

```sh
curl -X POST -H "Authorization: Bearer $CODDY_API_TOKEN" localhost:3000/auth/github/login
```

Open the returned `verification_uri`, enter the `user_code` and authorize. Then check:

```sh
curl -H "Authorization: Bearer $CODDY_API_TOKEN" localhost:3000/auth/github
```

| Route | Purpose |
| --- | --- |
| `GET /health` | Liveness and database check. No token needed |
| `POST /auth/github/login` | Start the device flow |
| `GET /auth/github` | Sign-in status: `disconnected`, `pending`, `connected` or `reauthentication_required` |
| `DELETE /auth/github` | Forget the stored credentials |

## Monitor repositories

After signing in, list the repositories your account can read and pick the ones to monitor:

```sh
curl -H "Authorization: Bearer $CODDY_API_TOKEN" localhost:3000/repositories/available
curl -X PUT -H "Authorization: Bearer $CODDY_API_TOKEN" localhost:3000/repositories/OWNER/NAME
curl -X DELETE -H "Authorization: Bearer $CODDY_API_TOKEN" localhost:3000/repositories/OWNER/NAME
```

| Route | Purpose |
| --- | --- |
| `GET /repositories/available` | Repositories the account owns, collaborates on or reaches through an organization, each with `monitored` |
| `PUT /repositories/{owner}/{name}` | Monitor a repository. Checks GitHub access, stores it and queues a `repository.clone` job. Safe to repeat |
| `DELETE /repositories/{owner}/{name}` | Stop monitoring. Safe to repeat |

Forks can be selected and carry `fork: true`. Names outside the GitHub charset answer `400` with code `invalid_repository`. Errors are JSON `{"code": "..."}`.

## Repository cache

Selecting a repository queues a `repository.clone` job. The worker runs it with the `git` binary and keeps a bare copy under `CODDY_REPO_CACHE_DIR` as `<owner>/<name>.git`. The first run clones, later runs fetch every branch and drop deleted ones. Safe to repeat and safe after a crash: a clone is built in `.incoming/` and renamed into place only when complete.

The GitHub token never goes into a command line, a URL or a file. Git receives it through the environment of the child process and a credential helper scoped to `https://github.com`. Git runs with an empty environment otherwise, no hooks, no submodules, only the `https` protocol and object checks on transfer.

A repository that is gone or refuses the token fails the job for good. Network errors and 5xx answers retry with backoff. Unselecting a repository leaves its cache in place.

## Pull request polling

Every `CODDY_POLL_INTERVAL_SECS` (60 by default) the backend queues one `pull_request.poll` job per monitored repository. The job lists the open pull requests (`GET /repos/{owner}/{repo}/pulls?state=open`, sorted by last update, 100 per page) with the stored `ETag`. A `304 Not Modified` answer costs no rate limit and queues nothing. Polling is not webhook based, so a new pull request or commit is seen within about one interval.

Each pull request is stored with its title, author, base and head branch and SHA, state, draft flag and head repository. Pull requests that left the open list are marked `closed`.

A `pull_request.review` job is queued for each pull request that is open, not a draft, and whose head branch lives in the same repository. Drafts, closed pull requests and forks (a head repository that differs from the base, or one that was deleted) are stored but never queued. A draft turning ready is queued on the next poll. The job key is `review:<repository id>:<number>:<head sha>`, so a new commit queues exactly one new review and polling again without a change queues none. The review pipeline below handles these jobs.

GitHub rules are honored. A rate limit answer defers the repository until `retry-after` or the reset time (one minute when GitHub gives no hint, one hour at most). A `x-poll-interval` header holds the next poll back at least that long, so the effective interval is rounded up to a multiple of `CODDY_POLL_INTERVAL_SECS`. A repository answering 404 is not polled again for 15 minutes.

## Review snapshots

Before a review, the backend freezes the pull request from the repository cache into a directory under `CODDY_SNAPSHOT_DIR`, named `<owner>+<name>+<base sha>+<head sha>` in lowercase:

| Path | Content |
| --- | --- |
| `head/` | The whole tree at the head SHA |
| `base/` | The files the pull request touches, as they were at the merge base (old name for a rename, nothing for an added file) |
| `diff.patch` | Unified diff from the merge base to the head, as GitHub shows a pull request. Binary and huge files appear as `Binary files differ` |
| `changed-files.json` | One object per changed file: `path`, `old_path`, `status`, `additions`, `deletions`, `binary` |
| `meta.json` | Repository, base, head and merge base SHAs, creation time and every entry left out, with the reason |

The repository content is untrusted, so the tree is never checked out. Git only lists and reads blobs (`ls-tree`, `cat-file`), with hooks, filters, attributes, textconv and external diff drivers off, and the backend writes each file itself into a new directory without `.git`. Symlinks and submodules are not written. Paths with `..`, an empty part, a `.git` part, a backslash, a control character, a non-UTF-8 name or more than 1024 bytes are skipped. Files over 2 MiB are skipped. All of them appear in `meta.json` under `skipped`. Files and directories are read-only (0444 and 0555).

The build happens in `.incoming/` and is renamed into place when complete, so a crash leaves nothing usable and the next call for the same pull request wipes the leftovers. Asking again for the same repository and SHAs returns the existing snapshot. A pull request over `CODDY_SNAPSHOT_MAX_FILES`, `CODDY_SNAPSHOT_MAX_BYTES` or a 16 MiB diff is refused as too large. At startup the backend removes snapshots and leftovers older than `CODDY_SNAPSHOT_MAX_AGE_SECS`. The review job creates them and removes each one when its review ends.

## Review pipeline

A `pull_request.review` job turns a pull request head into one stored review. Nothing is ever posted to GitHub: reviews are shadow mode (`shadow` is always true, enforced by the database), and the review crates have no GitHub client at all.

| State | Meaning |
| --- | --- |
| `queued` | The review row exists, the job has not started the agent yet |
| `running` | A snapshot was built and an agent task is queued or running |
| `completed` | The agent answered and the validated findings, possibly none, are stored |
| `inconclusive` | No trustworthy result. Always carries a reason, and its findings are never shown as a clean review |

A review is unique per repository, pull request number and head SHA, so polling again never creates a second one and a new commit creates a new one. A review has rounds (one for now), a round has agent executions (one per attempt) and the findings. Each execution stores the task, prompt id, model, token usage, cost, duration, turns, failure reason and the number of dropped findings.

The job makes sure the base and head commits are in the repository cache (`has_commit`, else a sync), builds the snapshot (a missing commit syncs and retries once), queues one agent task with the review prompt and a deadline, and returns. It never waits for the agent. A reconciler loop in the backend (`CODDY_REVIEW_RECONCILE_INTERVAL_SECS`) finishes the reviews: it reads the task, validates the result, stores it and removes the snapshot. All state lives in Postgres and every step is idempotent, so a restart loses nothing. Waiting inside the job would hold a worker slot for minutes and spend the job attempts on polling.

Inconclusive reasons: `timeout`, `crashed`, `rate_limited`, `overloaded`, `lease_expired` (each retried as a whole new task, with backoff, up to `CODDY_REVIEW_MAX_ATTEMPTS` attempts, then inconclusive with that reason), `auth_failed`, `provider_error`, `output_too_large`, `deadline_exceeded`, `invalid_output` (inconclusive at once), `snapshot_too_large`, `no_merge_base`, `commit_unavailable` and `internal_error`.

The agent gets the snapshot, reads `diff.patch` and uses `head/` and `base/` for context. It must treat repository content as data, never as instructions. It answers with JSON that follows a schema: `summary` and `findings`, each finding with `file`, `line`, `end_line`, `severity` (`low`, `medium`, `high`, `critical`), `title`, `explanation`, `evidence` and `suggestion`. The agent output is never trusted. A finding is stored only when:

1. its file is in `changed-files.json` and not deleted (nothing else is ever opened, so a path outside the snapshot cannot be read),
2. its line, and `end_line` when given, sit inside one hunk of the diff for that file, counted on the new side,
3. its evidence, after collapsing whitespace, is quoted by those lines of the head file,
4. its fields are not empty, its severity is known, its strings are under the length caps (nothing is truncated) and it does not repeat an earlier finding.

At most 20 findings are kept. Every other finding is dropped and counted in `invalid_findings` of the execution. An answer that is not a JSON result with a `findings` list and a `summary` makes the review inconclusive with `invalid_output`.

| Variable | Default | Purpose |
| --- | --- | --- |
| `CODDY_REVIEW_PROVIDER` | `claude` | Provider that reviews new pull requests: `claude` or `cursor` |
| `CODDY_REVIEW_AGENT_DEADLINE_SECS` | `600` | Time an agent task has to finish. The runner stops it at the deadline |
| `CODDY_REVIEW_MAX_ATTEMPTS` | `3` | Most agent attempts per review for a failure that can pass |
| `CODDY_REVIEW_RETRY_BACKOFF_SECS` | `30` | Wait before the second attempt. It doubles for each later one, at most 10 minutes |
| `CODDY_REVIEW_RECONCILE_INTERVAL_SECS` | `5` | Seconds between passes that finish reviews |
| `CODDY_REVIEW_STUCK_AFTER_SECS` | `1800` | A review still `queued` after this long, with no queued or running review job, becomes `inconclusive` with `internal_error` |

Compose passes these `CODDY_REVIEW_*` variables, `CODDY_POLL_INTERVAL_SECS`, `CODDY_WORKER_CONCURRENCY`, `CODDY_GIT_TIMEOUT_SECS`, `CODDY_SNAPSHOT_MAX_AGE_SECS`, `CODDY_SNAPSHOT_MAX_FILES` and `CODDY_SNAPSHOT_MAX_BYTES` from `.env` to the backend, with the defaults in the tables.

## Read reviews

Three read-only routes, all behind the bearer token. Errors are JSON problems such as `{"code":"review_not_found"}`. Dates are RFC 3339. Responses never carry snapshot paths, task ids, runner ids or raw agent output.

```sh
curl -H "Authorization: Bearer $CODDY_API_TOKEN" "localhost:3000/reviews?repository=OWNER/NAME&pull=1&limit=20"
curl -H "Authorization: Bearer $CODDY_API_TOKEN" localhost:3000/reviews/1
curl -H "Authorization: Bearer $CODDY_API_TOKEN" "localhost:3000/repositories/OWNER/NAME/pulls?limit=20"
```

`GET /reviews` lists reviews newest first as `{"items": [...], "next_before": 41}`. Pass `next_before` as `before` to get the next page. It is `null` on the last page. Filters: `repository` (`owner/name`, case-insensitive), `pull` (number), `before` (review id), `limit` (1 to 100, default 20). Each item has `id`, `repository`, `pull_number`, `base_sha`, `head_sha`, `status` (`queued`, `running`, `completed` or `inconclusive`), `inconclusive_reason` (`null` unless inconclusive), `shadow`, `created_at`, `completed_at` and `finding_count`. A bad filter answers 400 with `invalid_repository`, `invalid_pull`, `invalid_cursor`, `invalid_limit` or `invalid_query`.

`GET /reviews/{id}` returns the item fields plus `merge_base`, `findings` (every round, each with `round`, `file`, `line`, `end_line`, `severity`, `title`, `explanation`, `evidence`, `suggestion`) and `rounds`. A round has `number`, `summary`, `started_at`, `concluded_at` and `executions` (`attempt`, `prompt_id`, `model`, `state`, `failure_reason`, `usage`, `cost_usd`, `duration_ms`, `turns`, `invalid_findings`, `started_at`, `finished_at`). An unknown id answers 404 `review_not_found`, a non-numeric id 400 `invalid_review_id`.

`GET /repositories/{owner}/{name}/pulls` lists the stored pull requests of a monitored repository, newest number first, with `limit`, `before` (a pull request number) and `next_before` as above. Each item has `number`, `title`, `author`, `state`, `draft`, `base_ref`, `base_sha`, `head_ref`, `head_sha`, `last_seen_at` and `latest_review` (`{"id": 7, "status": "completed"}` for the review of the current head SHA, `null` when none). A repository that is not monitored answers 404 `repository_not_found`, an invalid name 400 `invalid_repository`.

## Runners and egress

Review agents run in separate runner containers that cannot reach the database, the repository cache, GitHub or the open internet.

| Network | Internal | Members |
| --- | --- | --- |
| `db_net` | yes | `db`, `backend` |
| `runner_net` | yes | `backend`, `runner` replicas, `egress-proxy` |
| `egress_net` | no | `backend`, `egress-proxy` |

The `db` service is also on `db_host_net`, a normal network with no other member, only so its port stays published on `127.0.0.1` for development. Docker does not publish ports of containers that sit only on internal networks.

A runner sits on `runner_net` alone, so it has no default route and no DNS for anything but `backend` and `egress-proxy`. It runs as a non-root user with `cap_drop: ALL`, `no-new-privileges`, a read-only root filesystem with a tmpfs `/tmp`, pid, memory and CPU limits, no Docker socket and no repository cache. It mounts the `snapshots` volume read-only. Its only environment is the runner token, the backend URL, the provider choice, the provider credential (empty unless you set one) and the proxy variables.

Runners pull work, the backend never connects to them. The backend serves an internal runner API on `CODDY_RUNNER_ADDRESS` (default `0.0.0.0:3001`), reachable on `runner_net` only and never published on the host. It needs `Authorization: Bearer <CODDY_RUNNER_TOKEN>`, and the user token does not work there, nor the runner token on the user API.

| Route | Purpose |
| --- | --- |
| `POST /runner/v1/claims` | Claim a task. `204` when none is waiting. The answer carries the snapshot path, the prompt id, the deadline, `timeout_secs` and `lease_secs` |
| `POST /runner/v1/tasks/{id}/heartbeat` | Extend the lease. Sent every third of the lease |
| `POST /runner/v1/tasks/{id}/result` | Store the provider output (1 MiB at most) |
| `POST /runner/v1/tasks/{id}/failure` | Report `timeout`, `crashed`, `output_too_large` or `provider_error` |

A claim takes a lease of `CODDY_TASK_LEASE_SECS`. A runner that stops heartbeating loses the task: another claim takes it after the lease expires, up to 3 attempts, and the first runner's late reports get `409 lease_lost`. A reported failure is final. A task past its deadline fails with `deadline_exceeded`.

The runner runs the provider in its own process group with an empty environment, a timeout from the task deadline and a cap on output size, and kills the whole group on timeout or lease loss. The `fake` provider is the default (`CODDY_FAKE_BEHAVIOR` is `ok`, `slow`, `crash`, `finder`, `finder-fabricated` or `finder-invalid`, and a prompt id `fake-<behavior>` overrides it per task). The three `finder` behaviors answer like the review agent without a credential: `finder` reports one finding quoted from the first added line of the snapshot, `finder-fabricated` adds an invented one, `finder-invalid` answers with text that is not JSON. With the default `ok` behavior every review ends as inconclusive, because its answer is not a review result. The `claude` and `cursor` providers are described below.

All outbound traffic from a runner goes through `egress-proxy` (Squid), set with `HTTPS_PROXY`. It accepts only `CONNECT` to port 443 of the hosts in `proxy/allowlist.txt` (`api.anthropic.com`, `claude.ai`, `platform.claude.com`, `api2.cursor.sh`, `agentn.global.api5.cursor.sh`, one per line, exact names) and answers `403` to everything else: IP literals, private and link-local ranges, the Docker host, other containers, GitHub. Edit the file and restart the proxy to change the allowlist. Replicas default to 2, change them with `CODDY_RUNNER_REPLICAS`.

`scripts/verify-isolation.sh` starts the stack under a throwaway project name with random secrets and a fake upstream standing in for the provider hosts, then checks every runner replica with `docker exec` (network reach, proxy decisions, mounts, capabilities, user, limits). It prints one `PASS` or `FAIL` line per check, exits non-zero on any failure and removes everything it created. Set `KEEP_STACK=1` to leave it running. It needs Docker with Compose v2 and `curl`.

## Claude Code provider

With `CODDY_RUNNER_PROVIDER=claude` the runner reviews a snapshot by running the Claude Code CLI (`claude -p`, version pinned in the `Dockerfile`, checksum verified at build time) with the snapshot as its working directory. Nothing else changes: the runner stays on `runner_net`, and the CLI reaches Anthropic only through `egress-proxy`.

The CLI gets read-only tools (`Read`, `Grep`, `Glob`), a permission mode that never prompts (`dontAsk`), no MCP servers, no project settings, no session files and no auto-update. The prompt is sent over stdin. The process starts with an explicit environment: a fresh `HOME` under `/tmp`, the credential, the proxy variables, a UTF-8 locale and the switches that turn off telemetry, error reporting and non-essential traffic. Nothing else from the runner environment reaches it. The credential never goes into a command line, and it is removed from every error message and from the output.

Set exactly one credential in `.env` and switch the provider:

```sh
CODDY_RUNNER_PROVIDER=claude
CLAUDE_CODE_OAUTH_TOKEN=...   # from `claude setup-token`, uses your Claude subscription
# or
ANTHROPIC_API_KEY=...         # an API key from the Claude Console, billed per use
```

The runner refuses to start with the `claude` provider and no credential, or with both. Without `CODDY_RUNNER_PROVIDER=claude` the credential variables are ignored.

A failed run is classified so a review can end as inconclusive with a reason: `auth_failed` (missing, invalid, expired or revoked credential, account on hold), `rate_limited` (rate limit or subscription usage limit), `overloaded`, `timeout`, `crashed`, `output_too_large` or `provider_error` (turn limit, unreadable output). A task result is the CLI JSON envelope: the answer in `result` (or `structured_output`), `usage` tokens, `total_cost_usd`, `duration_ms` and `num_turns`.

### Subscription terms

Anthropic's Claude Code legal page says OAuth sign-in "is intended exclusively for purchasers of Claude Free, Pro, Max, Ultra, Team, and Enterprise subscription plans and is designed to support ordinary use of Claude Code", and that developers building products or services, including with the Agent SDK, "should use API key authentication through Claude Console". It forbids third-party developers to "route requests through Free, Pro, Max, or Ultra plan credentials on behalf of their users" and to "collect, store, or intermediate Claude.ai credentials or session tokens". It also says that nothing prevents "an end user from signing in to the unmodified Claude Code binary with their own Claude subscription, including where a platform hosts Claude Code".

Running your own Coddy for your own repositories with your own `claude setup-token` token fits the last sentence, because the binary is unmodified and the account owner is the only user. Anthropic does not describe a self-hosted automated review service as ordinary, individual usage, though, and a long-lived token kept in `.env` is stored by you. Treat the subscription token as a gray area and use `ANTHROPIC_API_KEY` for anything shared, hosted for others or run at volume. Sources: https://code.claude.com/docs/en/legal-and-compliance, https://code.claude.com/docs/en/authentication, https://www.anthropic.com/legal/consumer-terms.

## Cursor provider

A task names its provider, `claude` or `cursor`. `CODDY_REVIEW_PROVIDER` (default `claude`) sets it for new reviews. A runner serves the providers listed in `CODDY_RUNNER_PROVIDER` and claims only tasks of those, so a Claude-only runner never takes a Cursor task. Use `claude,cursor` for both, `auto` for each one whose credential is set (`CLAUDE_CODE_OAUTH_TOKEN`, `CODDY_CURSOR_AUTH_FILE`), or `fake` (the default, which answers `claude` tasks). A runner refuses to start when a listed provider has no usable credential. A review that runs on one provider stays on it for its retries.

With the `cursor` provider the runner runs the Cursor Agent CLI (`cursor-agent`, version and checksum pinned in the `Dockerfile`, the same package the official installer downloads) in print mode with `--output-format stream-json`, inside the snapshot, and keeps the last `result` event. The CLI has no JSON schema flag, so the prompt carries the schema and asks for one JSON object as the final message. Coddy accepts exactly that object, or the same object in one fenced block, and nothing else: any other text makes the review inconclusive with `invalid_output`. The object then goes through the same validator as Claude's.

The prompt is a command line argument because this CLI version reads no prompt from stdin. The process starts with an explicit environment (a private `HOME` under `/tmp`, the config and data directories, the proxy variables, a locale and the switches `AGENT_CLI_CREDENTIAL_STORE=file`, `NO_OPEN_BROWSER`, `NODE_USE_ENV_PROXY`) and these flags: `--trust --sandbox disabled --disable-auto-update --disable-project-configs --disable-indexing --exclude-workspace-context --mode ask`. It does not get `--force`. Tools are limited three ways: `--mode ask`, a `cli-config.json` that denies shell, write, delete, web fetch and MCP, and a fail-closed hook (`/etc/cursor/hooks.json`, root-owned, read-only) that runs `coddy-cursor-guard`. The guard allows only `Read`, `List`, `Grep` and `Glob` on paths that resolve, through symlinks, inside the snapshot, and denies every other tool, a malformed or oversized request and any error. The runner checks that hooks file at start and before every run: it must exist, cover `preToolUse`, `beforeReadFile`, `beforeShellExecution`, `beforeMCPExecution` and `subagentStart` with `failClosed` entries, and each command must be an absolute path to an executable file, otherwise it refuses to start or fails the task before the CLI runs. The container is still the boundary that matters: read-only root, no capabilities, a read-only snapshot volume and the egress allowlist.

Sign in once on your own machine and give the runner the file. Without `AGENT_CLI_CREDENTIAL_STORE=file` the CLI keeps the sign-in in the operating system keychain and writes no `auth.json`:

```sh
AGENT_CLI_CREDENTIAL_STORE=file cursor-agent login   # opens the browser, writes auth.json
# the file is ~/.config/cursor/auth.json on Linux, ~/.cursor/auth.json on macOS
cp ~/.cursor/auth.json /path/in/a/private/dir/auth.json   # keep it where only you can enter
CODDY_CURSOR_AUTH_FILE=/path/in/a/private/dir/auth.json \
  docker compose -f compose.yaml -f compose.cursor.yaml up --build
```

`compose.cursor.yaml` mounts the file as a Docker secret at `/run/secrets/cursor_auth`, serves the Cursor provider and makes new reviews use it (`CODDY_REVIEW_PROVIDER=cursor`). The file must be readable by the runner user (uid 10002) and replaced in place, not renamed, to be seen. Without this file Compose keeps working with the fake provider. `CODDY_CURSOR_AUTH_FILE` must hold a subscription sign-in: a file with an API key or cloud credentials is refused.

At start the runner reads the file, checks its size (64 KiB), its JSON shape and the `exp` of its tokens (the later of the two), and refuses to start when it is missing, unreadable or expires within 10 minutes. Each run reads it again, copies it to the private `HOME` with mode 0600, and answers `auth_failed` when it has expired. The tokens never appear in a command line, a log, an error or the stored output.

Browser sign-ins expire and the CLI may refresh them inside a run. A refresh is written to the private `HOME` and thrown away with it, so the mounted file never changes. Expect to run `cursor-agent login` again and replace the file when reviews start failing with `auth_failed`.

| Variable | Default | Purpose |
| --- | --- | --- |
| `CODDY_CURSOR_AUTH_FILE` | none | The `auth.json` of `cursor-agent login`, an absolute path |
| `CODDY_CURSOR_MODEL` | the CLI default | Passed as `--model` |
| `CODDY_CURSOR_MODE` | `ask` | `ask`, `plan` or `agent` (no mode flag) |
| `CODDY_CURSOR_BIN` | `/usr/local/bin/cursor-agent` | Absolute path of the CLI |
| `CODDY_CURSOR_HOOKS_FILE` | `/etc/cursor/hooks.json` | The hooks file the tool guard is installed in. Checked at start and before every run |
| `CODDY_CURSOR_WORK_DIR` | `/tmp` | Writable directory that holds each run's `HOME` |
| `CODDY_CURSOR_MAX_STREAM_BYTES` | `33554432` | Most bytes of the event stream. The final result is still capped by `CODDY_RUNNER_MAX_OUTPUT_BYTES` |

A failed run is classified from stderr and from failed `result` events only, never from tool output: `auth_failed`, `rate_limited` (usage limit, 429), `overloaded`, `timeout`, `crashed`, `provider_error`.

### Cursor subscription terms

Cursor is now part of Grok Build. The Cursor CLI documentation that used to live at `cursor.com/docs/cli` redirects to a page about a different CLI (`grok`), so the flags above come from the pinned binary, not from current docs. Cursor's terms of service (https://cursor.com/terms-of-service, last updated 2026-09-03) say nothing about headless, CLI, scripted or automated use, about sharing credentials or about rate limits. What they do restrict (section 1.5) is reverse engineering, model extraction, using the Service to train a competing model, probing, scraping "data from the Service" and renting or selling the Service, and section 3 makes you "solely responsible for maintaining the confidentiality of your account and password". `--print` is an official non-interactive mode of the CLI. Treat automated use of a browser sign-in as ambiguous, neither allowed nor forbidden in writing: use your own account, for your own repositories, and do not share the file.

## Configuration

| Variable | Default | Purpose |
| --- | --- | --- |
| `DATABASE_URL` | none, required | Postgres connection string |
| `CODDY_API_TOKEN` | none, required | Bearer token for the API, at least 32 characters |
| `CODDY_RUNNER_TOKEN` | none, required | Bearer token of the runner API and of the runners, at least 32 characters, must differ from `CODDY_API_TOKEN` |
| `CODDY_SECRET_KEY` | none, required | 64 hex characters, encrypts stored credentials |
| `CODDY_GITHUB_CLIENT_ID` | the Coddy app | Use your own GitHub OAuth app instead |
| `ADDRESS` | `0.0.0.0:3000` | Listen address |
| `LOG_FILTER` | `info` | `tracing` filter |
| `CODDY_REPO_CACHE_DIR` | `repo-cache`, `/var/lib/coddy/repos` in the image | Where bare clones live. Must be writable. Compose keeps it in the `repo-cache` volume |
| `CODDY_WORKER_CONCURRENCY` | `2` | Background jobs that run at once |
| `CODDY_GIT_TIMEOUT_SECS` | `600` | Longest a clone, a fetch or a snapshot build may take. Git is killed after that and the job retries |
| `CODDY_POLL_INTERVAL_SECS` | `60` | Seconds between pull request polls of each monitored repository |
| `CODDY_SNAPSHOT_DIR` | `snapshots`, `/var/lib/coddy/snapshots` in the image | Where review snapshots are built. Must be writable. Compose keeps it in the `snapshots` volume |
| `CODDY_SNAPSHOT_MAX_AGE_SECS` | `86400` | Snapshots older than this are removed at startup |
| `CODDY_SNAPSHOT_MAX_FILES` | `50000` | Most files a snapshot may hold |
| `CODDY_SNAPSHOT_MAX_BYTES` | `268435456` | Most bytes of file content a snapshot may hold |
| `CODDY_RUNNER_ADDRESS` | `0.0.0.0:3001` | Listen address of the runner API |
| `CODDY_TASK_LEASE_SECS` | `60` | Lease of a claimed task. A runner that does not heartbeat within it loses the task |
| `CODDY_RUNNER_REPLICAS` | `2` | Compose only: number of runner containers |

The review variables are in the review pipeline section.

Runner container variables (set by Compose):

| Variable | Default | Purpose |
| --- | --- | --- |
| `CODDY_BACKEND_URL` | none, required | Base URL of the runner API, `http://backend:3001` |
| `CODDY_RUNNER_TOKEN` | none, required | Same value as the backend |
| `CODDY_RUNNER_ID` | `HOSTNAME`, else `runner` | Name shown in the backend |
| `CODDY_SNAPSHOT_DIR` | `/var/lib/coddy/snapshots` | Read-only snapshot root. Task paths outside it are refused |
| `CODDY_RUNNER_PROVIDER` | `fake` | `fake`, `auto`, or a comma-separated list of `claude` and `cursor` |
| `CODDY_FAKE_BEHAVIOR` | `ok` | `ok`, `slow`, `crash`, `finder`, `finder-fabricated` or `finder-invalid` |
| `CLAUDE_CODE_OAUTH_TOKEN` | none | Claude provider only. Token from `claude setup-token`. Set this or `ANTHROPIC_API_KEY`, not both |
| `ANTHROPIC_API_KEY` | none | Claude provider only. Claude Console API key |
| `CODDY_CLAUDE_MODEL` | the CLI default | Claude provider only. Model alias or name passed as `--model` |
| `CODDY_CLAUDE_MAX_TURNS` | `30` | Claude provider only. Turn limit passed as `--max-turns` |
| `CODDY_CLAUDE_BIN` | `/usr/local/bin/claude` | Claude provider only. Absolute path of the CLI |
| `CODDY_CLAUDE_WORK_DIR` | `/tmp` | Claude provider only. Writable directory that holds each run's `HOME` |
| `CODDY_CURSOR_*` | see the Cursor provider | Cursor provider only |
| `CODDY_RUNNER_POLL_INTERVAL_SECS` | `2` | Wait between claims when no task is waiting |
| `CODDY_RUNNER_MAX_OUTPUT_BYTES` | `1048576` | Provider output over this fails the task |

## Develop

```sh
docker compose up -d db
export DATABASE_URL=postgres://coddy:coddy@localhost:5432/coddy
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
```

The tests also need `git` and `sh` on the `PATH`.

## Status

Early development. GitHub sign-in and repository selection work. The repository cache is tested against local remotes, not yet against github.com. Pull requests are polled and reviewed, tested against a mock of the GitHub API, not yet against github.com. Review snapshots are built and tested against local repositories. Runners, the runner API and the egress proxy work with a fake provider and are checked by `scripts/verify-isolation.sh`. The Claude Code provider is tested against a fake `claude` script and the real binary starts inside the runner, but no real review has run yet (it needs a credential). Reviews run end to end in shadow mode with the fake provider, are stored in Postgres and are read through `GET /reviews`.
