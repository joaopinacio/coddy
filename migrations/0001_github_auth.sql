CREATE TABLE github_auth_state (
    id boolean PRIMARY KEY DEFAULT true CHECK (id),
    sealed_state bytea NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now()
);
