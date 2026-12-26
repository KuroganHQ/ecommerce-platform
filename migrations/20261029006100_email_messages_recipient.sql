DROP INDEX email_messages_list;
CREATE INDEX email_messages_list ON email_messages (tenant_id, id DESC) INCLUDE (to_email);
