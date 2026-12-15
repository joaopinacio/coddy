# coddy-backend

Backend of Coddy, an autonomous code review platform.

It watches GitHub repositories, reviews pull requests with AI agents, validates each finding and publishes the review to GitHub. It runs on its own, without any UI.

## Stack

Rust, axum, sqlx, PostgreSQL, Docker Compose.

## Run

```sh
cp .env.example .env
```

Set `CODDY_API_TOKEN` and `CODDY_SECRET_KEY` in `.env`. Generate each with `openssl rand -hex 32`. Then:

```sh
docker compose up --build
curl localhost:3000/health
```

Every route except `/health` needs `Authorization: Bearer <CODDY_API_TOKEN>`.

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

## Configuration

| Variable | Default | Purpose |
| --- | --- | --- |
| `DATABASE_URL` | none, required | Postgres connection string |
| `CODDY_API_TOKEN` | none, required | Bearer token for the API, at least 32 characters |
| `CODDY_SECRET_KEY` | none, required | 64 hex characters, encrypts stored credentials |
| `CODDY_GITHUB_CLIENT_ID` | the Coddy app | Use your own GitHub OAuth app instead |
| `ADDRESS` | `0.0.0.0:3000` | Listen address |
| `LOG_FILTER` | `info` | `tracing` filter |
| `CODDY_REPO_CACHE_DIR` | `repo-cache`, `/var/lib/coddy/repos` in the image | Where bare clones live. Must be writable. Compose keeps it in the `repo-cache` volume |
| `CODDY_WORKER_CONCURRENCY` | `2` | Background jobs that run at once |
| `CODDY_GIT_TIMEOUT_SECS` | `600` | Longest a clone or fetch may take. Git is killed after that and the job retries |

## Develop

```sh
docker compose up -d db
export DATABASE_URL=postgres://coddy:coddy@localhost:5432/coddy
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
```

The tests also need `git` on the `PATH`.

## Status

Early development. GitHub sign-in and repository selection work. The repository cache is tested against local remotes, not yet against github.com. Pull request polling and reviews are not implemented yet.
