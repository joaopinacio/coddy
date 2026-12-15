CREATE TABLE reviews (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    repository_id bigint NOT NULL,
    owner text NOT NULL CHECK (owner <> ''),
    name text NOT NULL CHECK (name <> ''),
    pull_number bigint NOT NULL CHECK (pull_number > 0),
    base_ref text NOT NULL CHECK (base_ref <> ''),
    base_sha text NOT NULL CHECK (base_sha <> ''),
    head_ref text NOT NULL CHECK (head_ref <> ''),
    head_sha text NOT NULL CHECK (head_sha <> ''),
    merge_base_sha text,
    status text NOT NULL CHECK (status IN ('queued', 'running', 'completed', 'inconclusive')),
    inconclusive_reason text,
    shadow boolean NOT NULL DEFAULT true CHECK (shadow),
    created_at timestamptz NOT NULL,
    completed_at timestamptz,
    UNIQUE (repository_id, pull_number, head_sha),
    CHECK ((status = 'inconclusive') = (inconclusive_reason IS NOT NULL)),
    CHECK ((status IN ('completed', 'inconclusive')) = (completed_at IS NOT NULL))
);

CREATE INDEX reviews_by_repository ON reviews (lower(owner), lower(name), id DESC);

CREATE TABLE review_rounds (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    review_id bigint NOT NULL REFERENCES reviews (id) ON DELETE CASCADE,
    number integer NOT NULL CHECK (number > 0),
    snapshot_path text NOT NULL,
    snapshot_removed boolean NOT NULL DEFAULT false,
    retry_at timestamptz,
    summary text,
    started_at timestamptz NOT NULL,
    concluded_at timestamptz,
    UNIQUE (review_id, number)
);

CREATE INDEX review_rounds_retry ON review_rounds (retry_at) WHERE retry_at IS NOT NULL;
CREATE INDEX review_rounds_snapshot_left ON review_rounds (id)
    WHERE concluded_at IS NOT NULL AND NOT snapshot_removed;

CREATE TABLE agent_executions (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    round_id bigint NOT NULL REFERENCES review_rounds (id) ON DELETE CASCADE,
    attempt integer NOT NULL CHECK (attempt > 0),
    task_id bigint NOT NULL,
    prompt_id text NOT NULL CHECK (prompt_id <> ''),
    model text,
    state text NOT NULL CHECK (state IN ('running', 'succeeded', 'failed')),
    failure_reason text,
    failure_detail text,
    input_tokens bigint NOT NULL DEFAULT 0 CHECK (input_tokens >= 0),
    output_tokens bigint NOT NULL DEFAULT 0 CHECK (output_tokens >= 0),
    cache_creation_input_tokens bigint NOT NULL DEFAULT 0 CHECK (cache_creation_input_tokens >= 0),
    cache_read_input_tokens bigint NOT NULL DEFAULT 0 CHECK (cache_read_input_tokens >= 0),
    cost_usd double precision,
    duration_ms bigint,
    turns integer,
    invalid_findings integer NOT NULL DEFAULT 0 CHECK (invalid_findings >= 0),
    started_at timestamptz NOT NULL,
    finished_at timestamptz,
    UNIQUE (round_id, attempt),
    CHECK ((state = 'failed') = (failure_reason IS NOT NULL)),
    CHECK ((state = 'running') = (finished_at IS NULL))
);

CREATE INDEX agent_executions_running ON agent_executions (id) WHERE state = 'running';

CREATE TABLE findings (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    round_id bigint NOT NULL REFERENCES review_rounds (id) ON DELETE CASCADE,
    position integer NOT NULL CHECK (position >= 0),
    file text NOT NULL CHECK (file <> ''),
    line integer NOT NULL CHECK (line > 0),
    end_line integer CHECK (end_line >= line),
    severity text NOT NULL CHECK (severity IN ('low', 'medium', 'high', 'critical')),
    title text NOT NULL CHECK (title <> ''),
    explanation text NOT NULL CHECK (explanation <> ''),
    evidence text NOT NULL CHECK (evidence <> ''),
    suggestion text,
    UNIQUE (round_id, position)
);
