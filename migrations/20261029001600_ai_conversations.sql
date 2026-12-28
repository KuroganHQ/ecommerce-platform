SET LOCAL lock_timeout = '5s';

CREATE TABLE ai_conversations (
    id         uuid NOT NULL,
    tenant_id  uuid NOT NULL REFERENCES platform.tenants (id),
    subject    text NOT NULL,
    title      text NOT NULL CHECK (length(title) BETWEEN 1 AND 100),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (id),
    UNIQUE (tenant_id, id)
);
CREATE INDEX ai_conversations_recent ON ai_conversations (tenant_id, subject, updated_at DESC);

CREATE TABLE ai_messages (
    id              uuid NOT NULL,
    tenant_id       uuid NOT NULL REFERENCES platform.tenants (id),
    conversation_id uuid NOT NULL,
    position        integer NOT NULL CHECK (position > 0),
    role            text NOT NULL CHECK (role IN ('user', 'assistant')),
    content         text CHECK (length(content) BETWEEN 1 AND 8000),
    context         jsonb,
    status          text CHECK (status IN ('pending', 'done', 'failed')),
    error           text CHECK (length(error) <= 64),
    prepared        jsonb NOT NULL DEFAULT '[]' CHECK (jsonb_typeof(prepared) = 'array'),
    links           jsonb NOT NULL DEFAULT '[]' CHECK (jsonb_typeof(links) = 'array'),
    transcript      jsonb NOT NULL DEFAULT '[]' CHECK (jsonb_typeof(transcript) = 'array'),
    turns           integer NOT NULL DEFAULT 0 CHECK (turns >= 0),
    tokens          bigint NOT NULL DEFAULT 0 CHECK (tokens >= 0),
    started_at      timestamptz,
    created_at      timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (id),
    UNIQUE (tenant_id, conversation_id, position),
    FOREIGN KEY (tenant_id, conversation_id) REFERENCES ai_conversations (tenant_id, id)
        ON DELETE CASCADE,
    CHECK (CASE role
           WHEN 'user' THEN content IS NOT NULL AND status IS NULL AND error IS NULL
           ELSE status IS NOT NULL AND context IS NULL
                AND (content IS NOT NULL) = (status = 'done')
                AND (error IS NOT NULL) = (status = 'failed')
           END)
);
CREATE UNIQUE INDEX ai_messages_one_pending ON ai_messages (tenant_id, conversation_id)
    WHERE status = 'pending';

ALTER TABLE ai_conversations ENABLE ROW LEVEL SECURITY;
ALTER TABLE ai_conversations FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON ai_conversations TO app_runtime
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
ALTER TABLE ai_messages ENABLE ROW LEVEL SECURITY;
ALTER TABLE ai_messages FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON ai_messages TO app_runtime
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
GRANT SELECT, INSERT, UPDATE ON ai_conversations, ai_messages TO app_runtime;
