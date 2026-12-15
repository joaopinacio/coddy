CREATE TABLE pull_requests (
    github_id bigint PRIMARY KEY CHECK (github_id > 0),
    repository_id bigint NOT NULL REFERENCES monitored_repositories (github_id) ON DELETE CASCADE,
    number bigint NOT NULL CHECK (number > 0),
    title text NOT NULL,
    author_login text,
    base_ref text NOT NULL CHECK (base_ref <> ''),
    base_sha text NOT NULL CHECK (base_sha <> ''),
    head_ref text NOT NULL CHECK (head_ref <> ''),
    head_sha text NOT NULL CHECK (head_sha <> ''),
    head_repository_id bigint,
    state text NOT NULL CHECK (state IN ('open', 'closed')),
    draft boolean NOT NULL,
    last_seen_at timestamptz NOT NULL,
    UNIQUE (repository_id, number)
);

CREATE INDEX pull_requests_open ON pull_requests (repository_id) WHERE state = 'open';

CREATE TABLE pull_request_polls (
    repository_id bigint PRIMARY KEY REFERENCES monitored_repositories (github_id) ON DELETE CASCADE,
    etag text,
    next_poll_at timestamptz,
    updated_at timestamptz NOT NULL
);
