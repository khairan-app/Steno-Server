-- Version 3: the same meeting recorded by several people (docs/design.md, section 7).

-- When the meeting was over, to compare it with others: its end or, for a file without one, the end of its last
-- sentence. What is on the server already has its end alone.
ALTER TABLE shared_meeting ADD COLUMN lasted_until INTEGER;
UPDATE shared_meeting SET lasted_until = coalesce(ended_at, started_at);

-- What is known of two entries beyond their times: one row for the two, the smaller id first. 'automatic' is a link
-- the server made, 'person' one that somebody made, 'undone' what somebody said is not the same meeting: it stays
-- when one of the two moves, so that the server never links them again. Who did it is in the log. Entries with the
-- same share id have no row: they are the same meeting, whatever anybody says.
CREATE TABLE same_meeting (
    one TEXT NOT NULL REFERENCES shared_meeting (id) ON DELETE CASCADE,
    other TEXT NOT NULL REFERENCES shared_meeting (id) ON DELETE CASCADE,
    state TEXT NOT NULL CHECK (state IN ('automatic', 'person', 'undone')),
    PRIMARY KEY (one, other),
    CHECK (one < other)
) STRICT;
CREATE INDEX same_meeting_other ON same_meeting (other);

-- The second of the two entries a link is between.
ALTER TABLE audit_event ADD COLUMN other_entry TEXT;
CREATE INDEX audit_event_other_entry ON audit_event (other_entry, action, at) WHERE other_entry IS NOT NULL;
