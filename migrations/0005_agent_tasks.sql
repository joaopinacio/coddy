CREATE TABLE agent_tasks (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    dedup_key text NOT NULL UNIQUE,
    snapshot_path text NOT NULL,
    prompt_id text NOT NULL,
    deadline timestamptz NOT NULL,
    state text NOT NULL CHECK (state IN ('queued', 'running', 'succeeded', 'failed')),
    attempt integer NOT NULL DEFAULT 0 CHECK (attempt >= 0),
    max_attempts integer NOT NULL CHECK (max_attempts > 0),
    runner_id text,
    lease_expires_at timestamptz,
    output text,
    failure_reason text,
    failure_message text,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK ((state = 'running') = (lease_expires_at IS NOT NULL)),
    CHECK ((state = 'running') = (runner_id IS NOT NULL)),
    CHECK ((state = 'succeeded') = (output IS NOT NULL)),
    CHECK ((state = 'failed') = (failure_reason IS NOT NULL))
);

CREATE INDEX agent_tasks_queued ON agent_tasks (id) WHERE state = 'queued';
CREATE INDEX agent_tasks_running_lease ON agent_tasks (lease_expires_at) WHERE state = 'running';
