ALTER TABLE agent_tasks
    ADD COLUMN provider text NOT NULL DEFAULT 'claude' CHECK (provider IN ('claude', 'cursor'));

DROP INDEX agent_tasks_queued;
CREATE INDEX agent_tasks_queued ON agent_tasks (provider, id) WHERE state = 'queued';
