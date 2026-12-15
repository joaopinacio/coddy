CREATE TABLE monitored_repositories (
    github_id bigint PRIMARY KEY CHECK (github_id > 0),
    owner text NOT NULL CHECK (owner <> ''),
    name text NOT NULL CHECK (name <> ''),
    default_branch text NOT NULL CHECK (default_branch <> ''),
    private boolean NOT NULL,
    fork boolean NOT NULL,
    selected_at timestamptz NOT NULL
);

CREATE INDEX monitored_repositories_full_name ON monitored_repositories (lower(owner), lower(name));
