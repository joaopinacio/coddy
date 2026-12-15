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

A `pull_request.review` job is queued for each pull request that is open, not a draft, and whose head branch lives in the same repository. Drafts, closed pull requests and forks (a head repository that differs from the base, or one that was deleted) are stored but never queued. A draft turning ready is queued on the next poll. The job key is `review:<repository id>:<number>:<head sha>`, so a new commit queues exactly one new review and polling again without a change queues none. Nothing handles `pull_request.review` jobs yet: they wait in the queue, untouched, until a review handler is registered.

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

The build happens in `.incoming/` and is renamed into place when complete, so a crash leaves nothing usable and the next call for the same pull request wipes the leftovers. Asking again for the same repository and SHAs returns the existing snapshot. A pull request over `CODDY_SNAPSHOT_MAX_FILES`, `CODDY_SNAPSHOT_MAX_BYTES` or a 16 MiB diff is refused as too large. At startup the backend removes snapshots and leftovers older than `CODDY_SNAPSHOT_MAX_AGE_SECS`. Nothing creates snapshots yet: the review job comes later.

## Runners and egress

Review agents run in separate runner containers that cannot reach the database, the repository cache, GitHub or the open internet.

| Network | Internal | Members |
| --- | --- | --- |
| `db_net` | yes | `db`, `backend` |
| `runner_net` | yes | `backend`, `runner` replicas, `egress-proxy` |
| `egress_net` | no | `backend`, `egress-proxy` |

The `db` service is also on `db_host_net`, a normal network with no other member, only so its port stays published on `127.0.0.1` for development. Docker does not publish ports of containers that sit only on internal networks.

A runner sits on `runner_net` alone, so it has no default route and no DNS for anything but `backend` and `egress-proxy`. It runs as a non-root user with `cap_drop: ALL`, `no-new-privileges`, a read-only root filesystem with a tmpfs `/tmp`, pid, memory and CPU limits, no Docker socket and no repository cache. It mounts the `snapshots` volume read-only. Its only environment is the runner token, the backend URL, the provider choice and the proxy variables.

Runners pull work, the backend never connects to them. The backend serves an internal runner API on `CODDY_RUNNER_ADDRESS` (default `0.0.0.0:3001`), reachable on `runner_net` only and never published on the host. It needs `Authorization: Bearer <CODDY_RUNNER_TOKEN>`, and the user token does not work there, nor the runner token on the user API.

| Route | Purpose |
| --- | --- |
| `POST /runner/v1/claims` | Claim a task. `204` when none is waiting. The answer carries the snapshot path, the prompt id, the deadline, `timeout_secs` and `lease_secs` |
| `POST /runner/v1/tasks/{id}/heartbeat` | Extend the lease. Sent every third of the lease |
| `POST /runner/v1/tasks/{id}/result` | Store the provider output (1 MiB at most) |
| `POST /runner/v1/tasks/{id}/failure` | Report `timeout`, `crashed`, `output_too_large` or `provider_error` |

A claim takes a lease of `CODDY_TASK_LEASE_SECS`. A runner that stops heartbeating loses the task: another claim takes it after the lease expires, up to 3 attempts, and the first runner's late reports get `409 lease_lost`. A reported failure is final. A task past its deadline fails with `deadline_exceeded`.

The runner runs the provider in its own process group with an empty environment, a timeout from the task deadline and a cap on output size, and kills the whole group on timeout or lease loss. Only the `fake` provider exists for now (`CODDY_FAKE_BEHAVIOR` is `ok`, `slow` or `crash`, and a prompt id `fake-ok`, `fake-slow` or `fake-crash` overrides it per task).

All outbound traffic from a runner goes through `egress-proxy` (Squid), set with `HTTPS_PROXY`. It accepts only `CONNECT` to port 443 of the hosts in `proxy/allowlist.txt` (`api.anthropic.com`, `claude.ai`, `platform.claude.com`, one per line, exact names) and answers `403` to everything else: IP literals, private and link-local ranges, the Docker host, other containers, GitHub. Edit the file and restart the proxy to change the allowlist. Replicas default to 2, change them with `CODDY_RUNNER_REPLICAS`.

`scripts/verify-isolation.sh` starts the stack under a throwaway project name with random secrets and a fake upstream standing in for `api.anthropic.com`, then checks every runner replica with `docker exec` (network reach, proxy decisions, mounts, capabilities, user, limits). It prints one `PASS` or `FAIL` line per check, exits non-zero on any failure and removes everything it created. Set `KEEP_STACK=1` to leave it running. It needs Docker with Compose v2 and `curl`.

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

Runner container variables (set by Compose):

| Variable | Default | Purpose |
| --- | --- | --- |
| `CODDY_BACKEND_URL` | none, required | Base URL of the runner API, `http://backend:3001` |
| `CODDY_RUNNER_TOKEN` | none, required | Same value as the backend |
| `CODDY_RUNNER_ID` | `HOSTNAME`, else `runner` | Name shown in the backend |
| `CODDY_SNAPSHOT_DIR` | `/var/lib/coddy/snapshots` | Read-only snapshot root. Task paths outside it are refused |
| `CODDY_RUNNER_PROVIDER` | `fake` | Provider adapter |
| `CODDY_FAKE_BEHAVIOR` | `ok` | `ok`, `slow` or `crash` |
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

Early development. GitHub sign-in and repository selection work. The repository cache is tested against local remotes, not yet against github.com. Pull requests are polled and review jobs are queued, tested against a mock of the GitHub API, not yet against github.com. Review snapshots are built and tested against local repositories, but no job calls them yet. Runners, the runner API and the egress proxy work with a fake provider and are checked by `scripts/verify-isolation.sh`. No real provider and no reviews yet.
