//! The audit log (guarantee G7): append-only, ids only, each event holding the hash of the one
//! before. No IP address (decided).
//!
//! `audit_head` keeps where the chain starts, which retention moves, and where it ends. Together
//! they show an event changed, removed or added. They do not show what someone with access to the
//! database can redo whole: every hash and the head, or an older copy of the database put back.

use std::io::Write;
use std::path::Path;
use std::time::Duration;

use rusqlite::types::Value;
use rusqlite::{Connection, OpenFlags, Row, Statement, TransactionBehavior, params, params_from_iter};
use sha2::{Digest, Sha256};

use crate::policy::PolicyChange;
use crate::rights::administers;
use crate::value::{Time, hex};
use crate::{Actor, Error, Id, Role, Store, Tx};

/// The length the maintainer decided, when the operator sets none.
pub const DEFAULT_RETENTION: Duration = Duration::from_secs(365 * 24 * 3600);

/// The shortest retention accepted: a length mistyped as zero must not empty the log.
const SHORTEST_RETENTION: Duration = Duration::from_secs(24 * 3600);

/// The interface an action came through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interface {
    App,
    Web,
    Mcp,
    Ai,
    Admin,
}

impl Interface {
    fn name(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::Web => "web",
            Self::Mcp => "mcp",
            Self::Ai => "ai",
            Self::Admin => "admin",
        }
    }
}

/// What a page of the log is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Sign-ins and devices.
    SignIns,
    /// Projects and roles.
    Projects,
    /// Meetings shared, withdrawn or removed.
    Sharing,
    /// Meetings read.
    Reading,
    /// Accounts and the administrator role.
    Administration,
    /// What happens to the log itself.
    Log,
}

impl Kind {
    pub const ALL: [Self; 6] = [Self::SignIns, Self::Projects, Self::Sharing, Self::Reading, Self::Administration, Self::Log];

    pub fn name(self) -> &'static str {
        match self {
            Self::SignIns => "sign_ins",
            Self::Projects => "projects",
            Self::Sharing => "sharing",
            Self::Reading => "reading",
            Self::Administration => "administration",
            Self::Log => "log",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }
}

/// Everything that can be logged: a closed list, each with the name it is written under and the
/// kind a page finds it by. The list, the names and the kinds are one, so none can be forgotten.
macro_rules! actions {
    ($($(#[$said:meta])* $action:ident $name:literal $kind:ident,)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(crate) enum Action {
            $($(#[$said])* $action,)*
        }

        impl Action {
            pub(crate) const ALL: &[Self] = &[$(Self::$action,)*];

            pub(crate) fn name(self) -> &'static str {
                match self {
                    $(Self::$action => $name,)*
                }
            }

            pub(crate) fn kind(self) -> Kind {
                match self {
                    $(Self::$action => Kind::$kind,)*
                }
            }

            /// Whether its events name a second entry.
            pub(crate) fn names_two(self) -> bool {
                matches!(self, Self::MeetingLinked | Self::MeetingLinkEnded | Self::MeetingLinkedByHand | Self::MeetingUnlinked)
            }
        }
    };
}

actions! {
    SignedIn "signed_in" SignIns,
    SignedOut "signed_out" SignIns,
    /// A rotated refresh token came back: its device was revoked.
    TokenReused "token_reused" SignIns,
    /// An authorization code came a second time: what the first use gave was revoked.
    CodeReused "code_reused" SignIns,
    DeviceRevoked "device_revoked" SignIns,
    /// The identity provider refused, or its last word grew too old: a device or a session ended.
    SignInEnded "sign_in_ended" SignIns,
    /// The server started with a rule of the configuration that is not what it was.
    PolicyChanged "policy_changed" Administration,
    AccountClosed "account_closed" Administration,
    AccountReopened "account_reopened" Administration,
    PersonErased "person_erased" Administration,
    AdministratorBootstrapped "administrator_bootstrapped" Administration,
    AdministratorGrantedByGroup "administrator_granted_by_group" Administration,
    AdministratorRemovedByGroup "administrator_removed_by_group" Administration,
    GroupAdded "group_added" Administration,
    GroupRenamed "group_renamed" Administration,
    GroupRemoved "group_removed" Administration,
    GroupRoleGranted "group_role_granted" Projects,
    GroupRoleChanged "group_role_changed" Projects,
    GroupRoleRemoved "group_role_removed" Projects,
    RoleGainedByGroup "role_gained_by_group" Projects,
    RoleChangedByGroup "role_changed_by_group" Projects,
    RoleLostByGroup "role_lost_by_group" Projects,
    ProjectCreated "project_created" Projects,
    ProjectRenamed "project_renamed" Projects,
    ProjectArchived "project_archived" Projects,
    ProjectReopened "project_reopened" Projects,
    ProjectDeleted "project_deleted" Projects,
    RoleGranted "role_granted" Projects,
    RoleChanged "role_changed" Projects,
    RoleRemoved "role_removed" Projects,
    /// The end of a role was given, moved or taken away, the role staying what it was.
    RoleEndChanged "role_end_changed" Projects,
    /// The end of a role passed.
    RoleEnded "role_ended" Projects,
    MeetingShared "meeting_shared" Sharing,
    MeetingUpdated "meeting_updated" Sharing,
    /// The same bytes shared again.
    MeetingUnchanged "meeting_unchanged" Sharing,
    MeetingWithdrawn "meeting_withdrawn" Sharing,
    /// An owner removed what someone else had shared.
    MeetingRemoved "meeting_removed" Sharing,
    /// An entry went to another project. Each of the two has its event, which does not name the other: who
    /// reads the log of one may not see the other.
    MeetingMovedOut "meeting_moved_out" Sharing,
    MeetingMovedIn "meeting_moved_in" Sharing,
    /// The server saw that two entries are of the same meeting, when one of them was shared, updated or moved.
    MeetingLinked "meeting_linked" Sharing,
    /// An update changed when a meeting took place: a link the server had made no longer holds.
    MeetingLinkEnded "meeting_link_ended" Sharing,
    /// Who shared one of two entries said that they are of the same meeting.
    MeetingLinkedByHand "meeting_linked_by_hand" Sharing,
    /// Who shared one of two entries said that they are not: linked until then, or only suggested.
    MeetingUnlinked "meeting_unlinked" Sharing,
    /// An owner's project file set or replaced the project's template.
    TemplateTaken "template_taken" Projects,
    FileFetched "file_fetched" Reading,
    /// The project's template, which holds its base context.
    TemplateFetched "template_fetched" Reading,
    /// The operator asked for every shared file and who may read it (`export-all`).
    EverythingExported "everything_exported" Reading,
    /// The operator asked for a copy of all the server keeps (`backup`). Of the log's own kind, so
    /// that one an hour does not fill what was read.
    BackupMade "backup_made" Log,
    EventsDeleted "events_deleted" Log,
    /// The data directory was filled from a backup.
    Restored "restored" Log,
    /// An administrator asked for everything one person did, for an account thought compromised.
    PersonLookedUp "person_looked_up" Log,
    /// An administrator downloaded the log.
    AuditExported "audit_exported" Log,
}

/// What happened, before it gets its number and hash. It can hold ids and members of closed lists:
/// there is no field a title, a name or free text would fit in.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Record {
    pub(crate) actor: Option<Id>,
    pub(crate) device: Option<Id>,
    pub(crate) interface: Interface,
    pub(crate) action: Action,
    /// Done with the administrator role, not as a member.
    pub(crate) as_administrator: bool,
    pub(crate) project: Option<Id>,
    pub(crate) entry: Option<Id>,
    pub(crate) share_id: Option<Id>,
    /// The other entry of a link.
    pub(crate) other_entry: Option<Id>,
    /// The person acted on.
    pub(crate) person: Option<Id>,
    pub(crate) target_device: Option<Id>,
    pub(crate) role: Option<Role>,
    pub(crate) deleted_up_to: Option<i64>,
    /// When the backup that was restored had been made.
    pub(crate) backup_at: Option<Time>,
    /// The browser's session that acted, or the one that was opened or ended.
    pub(crate) session: Option<Id>,
    /// The group of the directory the event is about, or that a role came from.
    pub(crate) group: Option<Id>,
    /// Where it was learnt that someone is, or is no longer, in a group.
    pub(crate) source: Option<Source>,
    /// The rule that changed, what it was and what it is.
    pub(crate) policy: Option<PolicyChange>,
    /// When the role the event is about ends, or ended.
    pub(crate) ends_at: Option<Time>,
}

/// What told the server who is in a group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    SignIn,
    Directory,
}

impl Record {
    pub(crate) fn new(action: Action, interface: Interface) -> Self {
        Self {
            actor: None,
            device: None,
            interface,
            action,
            as_administrator: false,
            project: None,
            entry: None,
            share_id: None,
            other_entry: None,
            person: None,
            target_device: None,
            role: None,
            deleted_up_to: None,
            backup_at: None,
            session: None,
            group: None,
            source: None,
            policy: None,
            ends_at: None,
        }
    }

    pub(crate) fn by(action: Action, actor: &Actor) -> Self {
        Self { actor: Some(actor.person), device: actor.device, session: actor.session, ..Self::new(action, actor.interface) }
    }
}

/// The columns that are hashed, in the order of the table. A new one goes at the end.
const COLUMNS: [&str; 23] = [
    "seq",
    "at",
    "actor",
    "device",
    "interface",
    "action",
    "as_administrator",
    "project",
    "entry",
    "share_id",
    "person",
    "target_device",
    "role",
    "deleted_up_to",
    "backup_at",
    "session",
    "group_id",
    "source",
    "policy",
    "policy_was",
    "policy_now",
    "ends_at",
    "other_entry",
];

/// A backup, or a data directory not yet brought up to date, may be of a version that had fewer columns: what it
/// lacks is read as empty, which is what its hashes say.
fn select(db: &Connection, filter: &str) -> Result<String, Error> {
    let mut there = db.prepare("SELECT name FROM pragma_table_info('audit_event')")?;
    let there: Vec<String> = there.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
    let columns =
        COLUMNS.map(|column| if there.iter().any(|name| name == column) { column.to_owned() } else { format!("NULL AS {column}") });
    Ok(format!("SELECT {}, prev, hash FROM audit_event {filter} ORDER BY seq", columns.join(", ")))
}

/// Every value with its column, its type and its length, so that no two different events read the
/// same. An empty column is left out: adding one later does not change the hashes already made.
fn encode(values: &[Value]) -> Vec<u8> {
    let mut out = b"khairan-audit-v1".to_vec();
    for (column, value) in (0_u8..).zip(values) {
        let integer;
        let (kind, bytes): (u8, &[u8]) = match value {
            Value::Null => continue,
            Value::Integer(i) => {
                integer = i.to_be_bytes();
                (1, &integer)
            }
            Value::Text(text) => (2, text.as_bytes()),
            Value::Blob(blob) => (3, blob),
            Value::Real(real) => {
                integer = real.to_be_bytes();
                (4, &integer)
            }
        };
        out.extend([column, kind]);
        out.extend((bytes.len() as u64).to_be_bytes());
        out.extend(bytes);
    }
    out
}

fn chain(prev: &[u8], values: &[Value]) -> Vec<u8> {
    Sha256::new().chain_update(prev).chain_update(encode(values)).finalize().to_vec()
}

/// Adds an event at the end of the chain, in the transaction of what it records.
pub(crate) fn append(db: &Connection, now: Time, record: &Record) -> Result<(), Error> {
    let (last, prev): (i64, Vec<u8>) = db.query_row("SELECT last_seq, last_hash FROM audit_head", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let id = |id: Option<Id>| id.map_or(Value::Null, |id| Value::Text(id.to_string()));
    let mut values = vec![
        Value::Integer(last + 1),
        Value::Integer(now.millis()),
        id(record.actor),
        id(record.device),
        Value::Text(record.interface.name().into()),
        Value::Text(record.action.name().into()),
        Value::Integer(record.as_administrator.into()),
        id(record.project),
        id(record.entry),
        id(record.share_id),
        id(record.person),
        id(record.target_device),
        record.role.map_or(Value::Null, |role| Value::Text(role.name().into())),
        record.deleted_up_to.map_or(Value::Null, Value::Integer),
        record.backup_at.map_or(Value::Null, |at| Value::Integer(at.millis())),
        id(record.session),
        id(record.group),
        record.source.map_or(Value::Null, |source| {
            Value::Text(match source {
                Source::SignIn => "sign_in".to_owned(),
                Source::Directory => "directory".to_owned(),
            })
        }),
        record.policy.map_or(Value::Null, |change| Value::Text(change.rule.to_owned())),
        record.policy.map_or(Value::Null, |change| Value::Text(change.was.text())),
        record.policy.map_or(Value::Null, |change| Value::Text(change.now.text())),
        record.ends_at.map_or(Value::Null, |at| Value::Integer(at.millis())),
        id(record.other_entry),
    ];
    let hash = chain(&prev, &values);
    values.extend([Value::Blob(prev), Value::Blob(hash.clone())]);
    let marks = vec!["?"; values.len()].join(", ");
    db.execute(&format!("INSERT INTO audit_event ({}, prev, hash) VALUES ({marks})", COLUMNS.join(", ")), params_from_iter(values))?;
    db.execute("UPDATE audit_head SET last_seq = ?1, last_hash = ?2", params![last + 1, hash])?;
    Ok(())
}

/// An event of the operator that is written by itself, before the command does what it says.
pub(crate) fn append_alone(db: &mut Connection, now: Time, action: Action) -> Result<(), Error> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    append(&tx, now, &Record::new(action, Interface::Admin))?;
    tx.commit()?;
    Ok(())
}

/// Follows the chain from its start to event `upto`. Gives the last number and hash reached, or the
/// number of the first event that does not fit.
fn walk(db: &Connection, upto: i64) -> Result<Result<(i64, Vec<u8>), i64>, Error> {
    let (mut seq, mut hash): (i64, Vec<u8>) =
        db.query_row("SELECT start_seq, start_hash FROM audit_head", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let mut statement = db.prepare(&select(db, "WHERE seq <= ?1")?)?;
    let mut rows = statement.query([upto])?;
    while let Some(row) = rows.next()? {
        let values = (0..COLUMNS.len()).map(|i| row.get(i)).collect::<Result<Vec<Value>, _>>()?;
        let number: i64 = row.get(0)?;
        let (prev, stored): (Value, Value) = (row.get(COLUMNS.len())?, row.get(COLUMNS.len() + 1)?);
        let expected = chain(&hash, &values);
        if number != seq + 1 || prev != Value::Blob(hash) || stored != Value::Blob(expected.clone()) {
            return Ok(Err(number.min(seq + 1)));
        }
        (seq, hash) = (number, expected);
    }
    Ok(Ok((seq, hash)))
}

/// What [`Store::verify_audit`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verification {
    Intact {
        events: u64,
    },
    /// The first event that does not fit: changed, missing, or not written by the server.
    Broken {
        at: i64,
    },
}

pub(crate) fn json_string(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// A second, read-only connection: a long read of the log does not stop the server.
pub(crate) fn reader(database: &Path) -> Result<Connection, Error> {
    let db = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch("PRAGMA temp_store = MEMORY")?;
    Ok(db)
}

/// The names of the columns, as an export writes them.
fn export_names(statement: &Statement<'_>) -> Vec<String> {
    statement.column_names().map(|n| if n == "at" || n == "backup_at" || n == "ends_at" { format!("{n}_ms") } else { n.into() }).collect()
}

/// One event as a line of JSON, its newline included.
fn line(names: &[String], row: &Row<'_>) -> Result<String, Error> {
    let mut line = String::from("{");
    for (i, name) in names.iter().enumerate() {
        let value: Value = row.get(i)?;
        if value == Value::Null {
            continue;
        }
        if line.len() > 1 {
            line.push(',');
        }
        json_string(&mut line, name);
        line.push(':');
        match value {
            Value::Integer(n) => line.push_str(&n.to_string()),
            Value::Text(text) => json_string(&mut line, &text),
            Value::Blob(blob) => json_string(&mut line, &hex(&blob)),
            Value::Real(_) | Value::Null => return Err(Error::Corrupt("audit event")),
        }
    }
    line.push_str("}\n");
    Ok(line)
}

/// Writes the log as JSON lines, one event per line, oldest first, one event in memory at a
/// time. The caller is the operator, or an administrator.
pub(crate) fn export(database: &Path, out: &mut impl Write) -> Result<u64, Error> {
    let db = reader(database)?;
    let mut statement = db.prepare(&select(&db, "")?)?;
    let names = export_names(&statement);
    let mut rows = statement.query([])?;
    let mut events = 0;
    while let Some(row) = rows.next()? {
        out.write_all(line(&names, row)?.as_bytes())?;
        events += 1;
    }
    Ok(events)
}

/// How many events one piece of a download looks at.
pub(crate) const PIECE: i64 = 1000;

/// A download of the log that was allowed and written in it: what it still has to send. Only
/// [`crate::Administration::export`] makes one.
#[derive(Debug)]
pub struct Export {
    /// Who asked for it, and must administer the server at each piece.
    pub(crate) actor: Actor,
    /// The last event sent.
    pub(crate) after: i64,
    /// The last one to send: the event of the download itself.
    pub(crate) upto: i64,
    pub(crate) from: Time,
    pub(crate) until: Time,
}

/// The next piece of a download, `None` when it is whole. It holds no transaction between two
/// pieces: a slow client keeps nothing of the database. Retention deleting what was not sent yet
/// is an error, so that the download is cut rather than short; so is an administrator who signed out,
/// or is not one any more.
pub(crate) fn export_piece(database: &Path, export: &mut Export) -> Result<Option<String>, Error> {
    let db = reader(database)?;
    let snapshot = db.unchecked_transaction()?;
    administers(&snapshot, &export.actor)?;
    let start: i64 = snapshot.query_row("SELECT start_seq FROM audit_head", [], |r| r.get(0))?;
    let mut piece = String::new();
    // A period may leave many pieces empty.
    while piece.is_empty() {
        if export.after >= export.upto {
            return Ok(None);
        }
        if export.after < start {
            return Err(Error::Conflict);
        }
        let end = export.after.saturating_add(PIECE).min(export.upto);
        let mut statement = snapshot.prepare(&select(&snapshot, "WHERE seq > ?1 AND seq <= ?2 AND (at >= ?3 AND at < ?4 OR seq = ?5)")?)?;
        let names = export_names(&statement);
        let mut rows = statement.query(params![export.after, end, export.from, export.until, export.upto])?;
        while let Some(row) = rows.next()? {
            piece.push_str(&line(&names, row)?);
        }
        export.after = end;
    }
    Ok(Some(piece))
}

/// Walks the whole chain and compares its end with the one that was kept.
pub(crate) fn verify(database: &Path) -> Result<Verification, Error> {
    let db = reader(database)?;
    // One view of the log, whatever the server writes meanwhile.
    let snapshot = db.unchecked_transaction()?;
    let (last, last_hash): (i64, Vec<u8>) =
        snapshot.query_row("SELECT last_seq, last_hash FROM audit_head", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(match walk(&snapshot, i64::MAX)? {
        Err(at) => Verification::Broken { at },
        Ok((seq, _)) if seq != last => Verification::Broken { at: seq.min(last) + 1 },
        Ok((seq, hash)) if hash != last_hash => Verification::Broken { at: seq },
        Ok(_) => Verification::Intact {
            events: snapshot.query_row("SELECT count(*) FROM audit_event", [], |r| r.get::<_, i64>(0))?.unsigned_abs(),
        },
    })
}

impl Store {
    /// Writes the log as JSON lines, one event per line, oldest first, one event in memory at a
    /// time. The caller is the operator, or an administrator.
    pub fn export_audit(&self, out: &mut impl Write) -> Result<u64, Error> {
        export(&self.database, out)
    }

    /// Walks the whole chain and compares its end with the one that was kept.
    pub fn verify_audit(&self) -> Result<Verification, Error> {
        verify(&self.database)
    }

    /// Deletes the events older than `keep`, oldest first, and logs that it did. The hash of the
    /// last deleted one becomes the start of the chain. A chain that does not hold up to there is
    /// left whole: retention must not erase the trace of tampering.
    pub fn prune_audit(&self, now: Time, keep: Duration) -> Result<u64, Error> {
        if keep < SHORTEST_RETENTION {
            return Err(Error::InvalidInput("retention shorter than a day"));
        }
        self.transaction(now, |tx| tx.change(|| tx.prune(now.minus(keep))))
    }
}

impl Tx<'_> {
    pub(crate) fn record(&self, record: &Record) -> Result<(), Error> {
        self.record_at(self.now, record)
    }

    /// For what happened before anyone was there to write it.
    pub(crate) fn record_at(&self, at: Time, record: &Record) -> Result<(), Error> {
        self.change(|| append(&self.db, at, record))?;
        self.events.set(self.events.get().saturating_add(1));
        Ok(())
    }

    fn prune(&self, cutoff: Time) -> Result<u64, Error> {
        // Only a run of the oldest events goes, even if the clock went backwards in between.
        let boundary: i64 = self.db.query_row(
            "SELECT coalesce((SELECT min(seq) - 1 FROM audit_event WHERE at >= ?1), (SELECT last_seq FROM audit_head))",
            [cutoff],
            |r| r.get(0),
        )?;
        let start: i64 = self.db.query_row("SELECT start_seq FROM audit_head", [], |r| r.get(0))?;
        if boundary <= start {
            return Ok(0);
        }
        let hash = match walk(&self.db, boundary)? {
            Ok((seq, hash)) if seq == boundary => hash,
            _ => return Err(Error::Corrupt("the audit log does not verify")),
        };
        let deleted = self.db.execute("DELETE FROM audit_event WHERE seq <= ?1", [boundary])?;
        self.db.execute("UPDATE audit_head SET start_seq = ?1, start_hash = ?2", params![boundary, hash])?;
        self.record(&Record { deleted_up_to: Some(boundary), ..Record::new(Action::EventsDeleted, Interface::Admin) })?;
        Ok(deleted as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_a_character_from_a_field_to_the_next_changes_the_hash() {
        let text = |t: &str| Value::Text(t.into());
        assert_ne!(chain(&[0; 32], &[text("ab"), text("c")]), chain(&[0; 32], &[text("a"), text("bc")]));
        assert_ne!(chain(&[0; 32], &[text("a"), Value::Null]), chain(&[0; 32], &[Value::Null, text("a")]));
        assert_ne!(chain(&[0; 32], &[Value::Integer(1)]), chain(&[0; 32], &[Value::Blob(1_i64.to_be_bytes().to_vec())]));
    }
}
