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

## Develop

```sh
docker compose up -d db
export DATABASE_URL=postgres://coddy:coddy@localhost:5432/coddy
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
```

## Status

Early development. Not usable yet.
