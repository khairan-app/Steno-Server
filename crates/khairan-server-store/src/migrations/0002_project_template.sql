-- Version 2: the template of a project (docs/design.md, section 7), which an owner's project file brings.

-- What the last one held, as a project file without a meeting that the server wrote. No row: none was taken. It
-- holds the project's base context, so it is a file like a meeting's, and nothing of it is here.
CREATE TABLE project_template (
    project_id TEXT PRIMARY KEY REFERENCES project (id),
    file_hash TEXT NOT NULL
) STRICT;
CREATE INDEX project_template_file ON project_template (file_hash);

-- The index of a project's history is made again in db.rs, for the actions added to the list its query reads.
DROP INDEX audit_event_history;
