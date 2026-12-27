-- Version 1: what the first slice needs (docs/design.md, section 14). A released migration is never
-- edited: a later need gets a new numbered file.

CREATE TABLE server (
    one INTEGER PRIMARY KEY CHECK (one = 1),
    server_id TEXT NOT NULL
) STRICT;

-- Keyed by issuer and subject. An e-mail address changes and gets reused: it is never a key.
CREATE TABLE person (
    id TEXT PRIMARY KEY,
    issuer TEXT NOT NULL,
    subject TEXT NOT NULL,
    name TEXT NOT NULL,
    email TEXT,
    -- 'admin' was named by the operator and stays one; 'group_admin' is one while the identity
    -- provider says so.
    server_role TEXT NOT NULL DEFAULT 'member' CHECK (server_role IN ('member', 'admin', 'group_admin')),
    closed_at INTEGER,
    -- When an administrator had the name erased (#87): name is then empty, email and issuer gone,
    -- and subject a keyed digest of the two, by which their sign-in is still refused.
    erased_at INTEGER,
    -- Whether a group let them create projects at their last sign-in: all that is kept of the groups.
    project_creator INTEGER NOT NULL DEFAULT 0 CHECK (project_creator IN (0, 1)),
    -- When they said they had read, in a browser, what the server keeps and shows. Asked once a
    -- person, not once a browser.
    notice_read_at INTEGER,
    -- When the identity provider last said which groups they are in, at a sign-in or when asked.
    groups_at INTEGER,
    UNIQUE (issuer, subject)
) STRICT;

-- Kept as long as its person: a token signed here names it long after it was replaced.
CREATE TABLE device (
    id TEXT PRIMARY KEY,
    person_id TEXT NOT NULL REFERENCES person (id),
    name TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    last_seen_at INTEGER NOT NULL,
    revoked_at INTEGER,
    -- When the identity provider last spoke of this sign-in, and when it was last asked.
    word_at INTEGER NOT NULL,
    asked_at INTEGER NOT NULL
) STRICT;
CREATE INDEX device_person ON device (person_id);

-- One token of each kind per device, as its SHA-256. A signed refresh token that is not the one
-- here was used before.
CREATE TABLE token (
    device_id TEXT NOT NULL REFERENCES device (id),
    kind TEXT NOT NULL CHECK (kind IN ('access', 'refresh')),
    hash BLOB NOT NULL UNIQUE,
    expires_at INTEGER NOT NULL,
    PRIMARY KEY (device_id, kind)
) STRICT;

-- A browser's sign-in, as the SHA-256 of its cookie. A credential: a backup leaves it out.
CREATE TABLE session (
    id TEXT PRIMARY KEY,
    person_id TEXT NOT NULL REFERENCES person (id),
    hash BLOB NOT NULL UNIQUE,
    created_at INTEGER NOT NULL,
    last_seen_at INTEGER NOT NULL,
    ends_at INTEGER NOT NULL,
    word_at INTEGER NOT NULL,
    asked_at INTEGER NOT NULL
) STRICT;
CREATE INDEX session_person ON session (person_id);

-- The identity provider's refresh token of a device or a session, encrypted with a key kept beside
-- the database. It goes with its sign-in, whatever ends it.
CREATE TABLE provider_token (
    held_by TEXT PRIMARY KEY,
    sealed BLOB NOT NULL
) STRICT;
CREATE TRIGGER provider_token_of_session AFTER DELETE ON session BEGIN
    DELETE FROM provider_token WHERE held_by = OLD.id;
END;
CREATE TRIGGER provider_token_of_closed_account AFTER UPDATE OF closed_at ON person WHEN NEW.closed_at IS NOT NULL BEGIN
    DELETE FROM provider_token WHERE held_by IN (SELECT id FROM device WHERE person_id = NEW.id);
END;
CREATE TRIGGER provider_token_of_device AFTER UPDATE OF revoked_at ON device WHEN NEW.revoked_at IS NOT NULL BEGIN
    DELETE FROM provider_token WHERE held_by = OLD.id;
END;

CREATE TABLE project (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    created_by TEXT NOT NULL REFERENCES person (id),
    created_at INTEGER NOT NULL,
    archived_at INTEGER
) STRICT;

CREATE TABLE project_grant (
    project_id TEXT NOT NULL REFERENCES project (id),
    person_id TEXT NOT NULL REFERENCES person (id),
    role TEXT NOT NULL CHECK (role IN ('reader', 'contributor', 'owner')),
    granted_by TEXT NOT NULL REFERENCES person (id),
    granted_at INTEGER NOT NULL,
    -- Given by an administrator at some time since the person joined: shown to the members.
    by_administrator INTEGER NOT NULL CHECK (by_administrator IN (0, 1)),
    -- From this moment the role is gone (rights.rs removes the row before anything else is asked).
    -- An owner's has none, so that a date never leaves a project without one.
    ends_at INTEGER CHECK (ends_at IS NULL OR role <> 'owner'),
    PRIMARY KEY (project_id, person_id)
) STRICT;
CREATE INDEX project_grant_person ON project_grant (person_id);
CREATE INDEX project_grant_end ON project_grant (ends_at) WHERE ends_at IS NOT NULL;

-- The groups of the directory that an administrator chose: the only ones the server knows. `value`
-- is what the provider sends, compared as it is.
CREATE TABLE directory_group (
    id TEXT PRIMARY KEY,
    value TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL
) STRICT;

-- Who the provider last said is in one of them.
CREATE TABLE group_member (
    person_id TEXT NOT NULL REFERENCES person (id),
    group_id TEXT NOT NULL REFERENCES directory_group (id),
    PRIMARY KEY (person_id, group_id)
) STRICT;
CREATE INDEX group_member_group ON group_member (group_id);

CREATE TABLE group_grant (
    project_id TEXT NOT NULL REFERENCES project (id),
    group_id TEXT NOT NULL REFERENCES directory_group (id),
    role TEXT NOT NULL CHECK (role IN ('reader', 'contributor', 'owner')),
    granted_by TEXT NOT NULL REFERENCES person (id),
    granted_at INTEGER NOT NULL,
    by_administrator INTEGER NOT NULL CHECK (by_administrator IN (0, 1)),
    PRIMARY KEY (project_id, group_id)
) STRICT;
CREATE INDEX group_grant_group ON group_grant (group_id);

-- Every role a person has in a project, their own and their groups', several rows when they have
-- several: the highest is theirs. Whatever asks who is in a project reads this, never one of the two
-- tables alone. It groups nothing, so that a query's filter reaches the tables' indexes.
CREATE VIEW project_role AS
SELECT project_id, person_id, CASE role WHEN 'owner' THEN 3 WHEN 'contributor' THEN 2 ELSE 1 END AS rank,
    NULL AS group_id, granted_by, granted_at, by_administrator, ends_at
FROM project_grant
UNION ALL
SELECT g.project_id, m.person_id, CASE g.role WHEN 'owner' THEN 3 WHEN 'contributor' THEN 2 ELSE 1 END,
    g.group_id, g.granted_by, g.granted_at, g.by_administrator, NULL
FROM group_grant g JOIN group_member m ON m.group_id = g.group_id;

-- `id` is the contract's entry. No title: it is only needed by the search index, which comes later.
CREATE TABLE shared_meeting (
    id TEXT PRIMARY KEY,
    share_id TEXT NOT NULL,
    shared_by TEXT NOT NULL REFERENCES person (id),
    project_id TEXT NOT NULL REFERENCES project (id),
    file_hash TEXT NOT NULL,
    -- The bytes of the file, as stored: what the storage limits count (limits.rs).
    size INTEGER NOT NULL CHECK (size >= 0),
    exported_at INTEGER NOT NULL,
    uploaded_at INTEGER NOT NULL,
    transcript INTEGER NOT NULL CHECK (transcript IN (0, 1)),
    started_at INTEGER,
    ended_at INTEGER,
    UNIQUE (shared_by, share_id)
) STRICT;
-- With the size, so that what a project, or the server, holds is added up from the index alone.
CREATE INDEX shared_meeting_project ON shared_meeting (project_id, size);
CREATE INDEX shared_meeting_file ON shared_meeting (file_hash);
-- What one person shared, a page at a time (trace.rs).
CREATE INDEX shared_meeting_sharer ON shared_meeting (shared_by, project_id, uploaded_at, id, size);

CREATE TABLE subscription (
    person_id TEXT NOT NULL REFERENCES person (id),
    project_id TEXT NOT NULL REFERENCES project (id),
    PRIMARY KEY (person_id, project_id)
) STRICT;

-- The rules of the configuration the server last started with (policy.rs).
CREATE TABLE policy (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
) STRICT;

-- Ids and members of closed lists only. No IP address (decided).
CREATE TABLE audit_event (
    seq INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    actor TEXT,
    device TEXT,
    interface TEXT NOT NULL,
    action TEXT NOT NULL,
    as_administrator INTEGER NOT NULL,
    project TEXT,
    entry TEXT,
    share_id TEXT,
    person TEXT,
    target_device TEXT,
    role TEXT,
    deleted_up_to INTEGER,
    backup_at INTEGER,
    session TEXT,
    group_id TEXT,
    source TEXT,
    policy TEXT,
    policy_was TEXT,
    policy_now TEXT,
    ends_at INTEGER,
    prev BLOB NOT NULL,
    hash BLOB NOT NULL
) STRICT;

-- The index of a project's history is made in db.rs, from the list its query reads.

-- One for each way into the pages of the log (journal.rs), each in the order of a page: by time,
-- then by number, which every index ends with. Each costs at every event written.
CREATE INDEX audit_event_action ON audit_event (action, at);
CREATE INDEX audit_event_project ON audit_event (project, action, at) WHERE project IS NOT NULL;
CREATE INDEX audit_event_entry ON audit_event (entry, action, at) WHERE entry IS NOT NULL;
CREATE INDEX audit_event_actor ON audit_event (actor, action, at) WHERE actor IS NOT NULL;
CREATE INDEX audit_event_person ON audit_event (person, action, at) WHERE person IS NOT NULL;

-- Where the chain starts (retention moves it) and where it ends (so that a cut end shows).
CREATE TABLE audit_head (
    one INTEGER PRIMARY KEY CHECK (one = 1),
    start_seq INTEGER NOT NULL,
    start_hash BLOB NOT NULL,
    last_seq INTEGER NOT NULL,
    last_hash BLOB NOT NULL
) STRICT;
INSERT INTO audit_head VALUES (1, 0, zeroblob(32), 0, zeroblob(32));
