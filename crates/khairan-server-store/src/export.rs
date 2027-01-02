//! `export-all` (docs/design.md, section 4): everything that was shared, as the files the server keeps,
//! and a JSON file that says whose they are. The app opens them without any server.
//!
//! A folder: `projects/<project id>/<entry id>.khairan`, `project.khairan` beside them for the template
//! of a project that has one, and `export.json`, written last, which says that the export is whole. No title and
//! no name is in a path. It is no backup: nothing restores it.

use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension as _, Row};

use crate::audit::{self, Action, json_string};
use crate::backup::{FileOf, copy_named, create, follow, live_row, new_folder, outside, sign_everyone_out, snapshot, sync_directory};
use crate::rights::forget_ended_roles;
use crate::value::Time;
use crate::{Error, FileHash, Id, Operator, Role, same_meeting};

/// What `export.json` says of the server it comes from.
#[derive(Clone, Copy, Debug)]
pub struct ServedBy<'a> {
    pub name: &'a str,
    pub version: &'a str,
}

/// How much was exported.
#[derive(Clone, Copy, Debug)]
pub struct Exported {
    pub projects: u64,
    pub meetings: u64,
}

impl Operator {
    /// Writes everything that was shared into `to`, a folder that does not exist yet, while the
    /// server runs or not. The log gets its event first: without it nothing is exported (G7). No
    /// lock is held while it lasts, and an export that fails is removed.
    pub fn export_all(&self, now: Time, server: &ServedBy<'_>, to: &Path) -> Result<Exported, Error> {
        self.export_with(now, server, to, || {}, || {})
    }

    /// What a running server does meanwhile: `copying` runs after the snapshot and before the
    /// files, `listing` after the files and before `export.json`.
    fn export_with(
        &self,
        now: Time,
        server: &ServedBy<'_>,
        to: &Path,
        copying: impl FnOnce(),
        listing: impl FnOnce(),
    ) -> Result<Exported, Error> {
        let data = self.directory();
        let (to, parent) = outside(data, to)?;
        let mut live = self.connect()?;
        new_folder(&to)?;
        let written = audit::append_alone(&mut live, now, Action::EverythingExported).and_then(|()| {
            let partial = to.join("server.db.partial");
            let copy = snapshot(&live, &partial)?;
            sign_everyone_out(&copy, now)?;
            forget_ended_roles(&copy, now)?;
            let export = Export { live: &live, copy: &copy, files: data.join("files"), to: &to };
            copying();
            export.files()?;
            listing();
            let done = export.list(now, server)?;
            copy.close().map_err(|(_, e)| e)?;
            fs::remove_file(&partial)?;
            // Last: what says that all the rest is there.
            fs::rename(to.join(LIST_PARTIAL), to.join("export.json"))?;
            sync_directory(&to)?;
            Ok(done)
        });
        if written.is_err() {
            // Made by this call, a moment ago: nothing of anyone else is in it.
            let _ = fs::remove_dir_all(&to);
        }
        let done = written?;
        sync_directory(&parent)?;
        Ok(done)
    }
}

const LIST_PARTIAL: &str = "export.json.partial";

/// The path of a file, from the export's folder.
fn file_path(project: Id, of: FileOf) -> String {
    match of {
        FileOf::Entry(entry) => format!("projects/{project}/{entry}.khairan"),
        // No id is this word.
        FileOf::Template(_) => format!("projects/{project}/project.khairan"),
    }
}

/// The files of one project, its template and 2,000 entries at most: what is held in memory does not
/// grow with the number of projects.
fn files_of(copy: &Connection, project: Id) -> Result<Vec<(FileOf, FileHash)>, Error> {
    let template = copy
        .query_row("SELECT file_hash FROM project_template WHERE project_id = ?1", [project], |r| r.get(0))
        .optional()?
        .map(|hash| (FileOf::Template(project), hash));
    let mut entries = copy.prepare("SELECT id, file_hash FROM shared_meeting WHERE project_id = ?1 ORDER BY id")?;
    let entries = entries.query_map([project], |r| Ok((FileOf::Entry(r.get(0)?), r.get(1)?)))?;
    Ok(template.into_iter().map(Ok).chain(entries).collect::<Result<_, _>>()?)
}

struct Export<'a> {
    live: &'a Connection,
    /// The snapshot: what is exported, less what leaves the server meanwhile.
    copy: &'a Connection,
    /// Where the server keeps the shared files.
    files: PathBuf,
    to: &'a Path,
}

impl Export<'_> {
    fn copy_file(&self, project: Id, named: (FileOf, FileHash)) -> Result<(), Error> {
        let target = self.to.join(file_path(project, named.0));
        copy_named(self.live, self.copy, &self.files, named, |_| Some(target.clone()))?;
        Ok(())
    }

    fn files(&self) -> Result<(), Error> {
        new_folder(&self.to.join("projects"))?;
        let mut projects = self.copy.prepare("SELECT id FROM project ORDER BY id")?;
        for project in projects.query_map([], |r| r.get::<_, Id>(0))? {
            let project = project?;
            let files = files_of(self.copy, project)?;
            if !files.is_empty() {
                new_folder(&self.to.join("projects").join(project.to_string()))?;
            }
            for named in files {
                self.copy_file(project, named)?;
            }
        }
        Ok(())
    }

    /// Follows what the server did while the files were copied: what was withdrawn or deleted
    /// leaves the export, what was updated is copied again. A meeting moved to another project stays
    /// where it was in the copy.
    fn catch_up(&self, project: Id) -> Result<(), Error> {
        for (of, hash) in files_of(self.copy, project)? {
            let target = self.to.join(file_path(project, of));
            if live_row(self.live, of)?.is_some_and(|(now, _)| now == hash) {
                continue;
            }
            fs::remove_file(target)?;
            if let Some(now) = follow(self.live, self.copy, of)? {
                self.copy_file(project, (of, now))?;
            }
        }
        Ok(())
    }

    /// Writes `export.json` under its partial name, a project at a time.
    fn list(&self, now: Time, server: &ServedBy<'_>) -> Result<Exported, Error> {
        let mut out = BufWriter::new(create(&self.to.join(LIST_PARTIAL))?);
        write!(
            out,
            "{{\"version\":1,\"made_at\":{},\"server_version\":{},\"server_name\":{},\"projects\":[",
            text(&now.rfc3339()),
            text(server.version),
            text(server.name)
        )?;
        let mut done = Exported { projects: 0, meetings: 0 };
        let mut projects = self.copy.prepare("SELECT id, name, archived_at IS NOT NULL FROM project ORDER BY id")?;
        let mut rows = projects.query([])?;
        while let Some(row) = rows.next()? {
            let (id, name, archived): (Id, String, bool) = (row.get(0)?, row.get(1)?, row.get(2)?);
            let folder = self.to.join("projects").join(id.to_string());
            let gone = !self.live.prepare("SELECT 1 FROM project WHERE id = ?1")?.exists([id])?;
            self.catch_up(id)?;
            // A project is deleted with its meetings: one that is left was moved to another before, which this
            // copy may not know. It is exported from where it was.
            if gone && !self.copy.prepare("SELECT 1 FROM shared_meeting WHERE project_id = ?1")?.exists([id])? {
                if folder.try_exists()? {
                    fs::remove_dir_all(folder)?;
                }
                continue;
            }
            if done.projects > 0 {
                out.write_all(b",")?;
            }
            done.projects += 1;
            let template = live_row(self.copy, FileOf::Template(id))?.map(|_| text(&file_path(id, FileOf::Template(id))));
            let template = template.as_deref().unwrap_or("null");
            write!(out, "\n{{\"id\":\"{id}\",\"name\":{},\"archived\":{archived},\"template\":{template},\"groups\":[", text(&name))?;
            self.groups(&mut out, id)?;
            out.write_all(b"],\"members\":[")?;
            self.members(&mut out, id)?;
            out.write_all(b"],\"meetings\":[")?;
            done.meetings += self.meetings(&mut out, id)?;
            out.write_all(b"]}")?;
            if folder.try_exists()? {
                // Gone when everything in it was withdrawn.
                if fs::remove_dir(&folder).is_err() {
                    sync_directory(&folder)?;
                }
            }
        }
        out.write_all(b"\n]}\n")?;
        out.into_inner().map_err(std::io::IntoInnerError::into_error)?.sync_all()?;
        sync_directory(&self.to.join("projects"))?;
        Ok(done)
    }

    /// The groups of the directory that have a role in the project, members known or not.
    fn groups(&self, out: &mut impl Write, project: Id) -> Result<(), Error> {
        let sql = "SELECT d.id, d.name, g.role FROM group_grant g JOIN directory_group d ON d.id = g.group_id
                   WHERE g.project_id = ?1 ORDER BY d.name, d.id";
        array(self.copy, sql, project, out, |r| {
            let (id, name, role): (Id, String, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
            Ok(format!("{{\"id\":\"{id}\",\"name\":{},\"role\":{}}}", text(&name), text(&role)))
        })?;
        Ok(())
    }

    fn members(&self, out: &mut impl Write, project: Id) -> Result<(), Error> {
        let mut through = self.copy.prepare(
            "SELECT d.id, d.name FROM group_grant g JOIN group_member m ON m.group_id = g.group_id
             JOIN directory_group d ON d.id = g.group_id WHERE g.project_id = ?1 AND m.person_id = ?2 ORDER BY d.name, d.id",
        )?;
        let sql = "SELECT p.id, iif(p.erased_at IS NULL, p.name, NULL), p.email, p.closed_at IS NOT NULL, r.rank, g.role, g.ends_at
                   FROM (SELECT person_id, project_id, max(rank) AS rank FROM project_role WHERE project_id = ?1 GROUP BY person_id) r
                   JOIN person p ON p.id = r.person_id
                   LEFT JOIN project_grant g ON g.project_id = r.project_id AND g.person_id = r.person_id
                   ORDER BY p.name, p.id";
        array(self.copy, sql, project, out, |r| {
            let id: Id = r.get(0)?;
            let direct: Option<String> = r.get(5)?;
            let ends = r.get::<_, Option<Time>>(6)?.map_or_else(|| "null".to_owned(), |at| text(&at.rfc3339()));
            let groups = through
                .query_map([project, id], |g| Ok((g.get::<_, Id>(0)?, g.get::<_, String>(1)?)))?
                .map(|g| g.map(|(id, name)| format!("{{\"id\":\"{id}\",\"name\":{}}}", text(&name))))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(format!(
                "{{{},\"role\":{},\"direct_role\":{},\"ends_at\":{ends},\"through_groups\":[{}]}}",
                person(r, 0)?,
                text(Role::ranked(r.get(4)?)?.name()),
                direct.as_deref().map_or_else(|| "null".to_owned(), text),
                groups.join(",")
            ))
        })?;
        Ok(())
    }

    fn meetings(&self, out: &mut impl Write, project: Id) -> Result<u64, Error> {
        let same = same_meeting::of_project(self.copy, project)?;
        let sql = "SELECT p.id, iif(p.erased_at IS NULL, p.name, NULL), p.email, p.closed_at IS NOT NULL,
                          m.id, m.share_id, m.uploaded_at, m.exported_at, m.started_at, m.ended_at, m.transcript
                   FROM shared_meeting m JOIN person p ON p.id = m.shared_by WHERE m.project_id = ?1 ORDER BY m.id";
        array(self.copy, sql, project, out, |r| {
            let (entry, share_id): (Id, Id) = (r.get(4)?, r.get(5)?);
            let time = |column| -> Result<String, Error> {
                Ok(r.get::<_, Option<Time>>(column)?.map_or_else(|| "null".to_owned(), |at| text(&at.rfc3339())))
            };
            let same_as: Vec<String> = same.get(&entry).into_iter().flatten().map(|other| format!("\"{other}\"")).collect();
            Ok(format!(
                "\n{{\"entry_id\":\"{entry}\",\"share_id\":\"{share_id}\",\"file\":\"{}\",\"shared_by\":{{{}}},\
                 \"uploaded_at\":{},\"exported_at\":{},\"started_at\":{},\"ended_at\":{},\"transcript\":{},\"same_as\":[{}]}}",
                file_path(project, FileOf::Entry(entry)),
                person(r, 0)?,
                time(6)?,
                time(7)?,
                time(8)?,
                time(9)?,
                r.get::<_, bool>(10)?,
                same_as.join(",")
            ))
        })
    }
}

/// A JSON string.
fn text(value: &str) -> String {
    let mut out = String::new();
    json_string(&mut out, value);
    out
}

/// The fields of a person, from four columns: id, name, address, closed. No name: it was erased,
/// and the list says so in English, as the rest of it.
fn person(r: &Row<'_>, at: usize) -> Result<String, Error> {
    let (id, name, email, closed): (Id, Option<String>, Option<String>, bool) =
        (r.get(at)?, r.get(at + 1)?, r.get(at + 2)?, r.get(at + 3)?);
    let email = email.as_deref().map_or_else(|| "null".to_owned(), text);
    let name = text(name.as_deref().unwrap_or("former member"));
    Ok(format!("\"id\":\"{id}\",\"name\":{name},\"email\":{email},\"account_closed\":{closed}"))
}

/// Writes the elements of an array, one per row of a query about a project, and counts them. One is
/// held in memory at a time.
fn array(
    db: &Connection,
    sql: &str,
    project: Id,
    out: &mut impl Write,
    mut element: impl FnMut(&Row<'_>) -> Result<String, Error>,
) -> Result<u64, Error> {
    let mut statement = db.prepare(sql)?;
    let mut rows = statement.query([project])?;
    let mut written = 0;
    while let Some(row) = rows.next()? {
        if written > 0 {
            out.write_all(b",")?;
        }
        out.write_all(element(row)?.as_bytes())?;
        written += 1;
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Right;
    use crate::backup::tests::Server;

    impl Server {
        fn export(&self, copying: impl FnOnce(), listing: impl FnOnce()) -> (PathBuf, Exported) {
            let to = self.root.join("export");
            let server = ServedBy { name: "Orbis", version: "0.0.0-test" };
            let operator = Operator::open(&self.root.join("data")).unwrap();
            let done = operator.export_with(Time::now(), &server, &to, copying, listing).unwrap();
            (to, done)
        }

        fn withdraw(&self, entry: Id) {
            self.store.transaction(Time::now(), |tx| tx.authorize_entry(&self.ada, entry, Right::Read)?.withdraw(entry)).unwrap();
        }

        fn other_project(&self, name: &str) -> Id {
            self.store.transaction(Time::now(), |tx| Ok(tx.create_project(&self.ada, name)?.project())).unwrap()
        }

        fn move_to(&self, entry: Id, to: Id) {
            let moved = self.store.transaction(Time::now(), |tx| {
                let to = tx.authorize(&self.ada, to, Right::Contribute)?;
                tx.authorize_entry(&self.ada, entry, Right::Read)?.move_to(entry, &to, |_| Ok(true))
            });
            moved.unwrap();
        }

        /// What the export holds of an entry: its file, if there is one, and that the list agrees.
        fn exported(&self, to: &Path, entry: Id) -> Option<String> {
            let listed = fs::read_to_string(to.join("export.json")).unwrap().contains(&entry.to_string());
            let file = fs::read_to_string(to.join(file_path(self.project, FileOf::Entry(entry)))).ok();
            assert_eq!(listed, file.is_some(), "the list and the files disagree");
            file
        }
    }

    #[test]
    fn a_meeting_withdrawn_between_the_snapshot_and_the_copy_is_not_in_it() {
        let server = Server::new();
        let gone = server.share(Id::random().unwrap(), 1, "to be withdrawn");
        let kept = server.share(Id::random().unwrap(), 1, "kept");
        let (to, done) = server.export(|| server.withdraw(gone), || {});
        assert_eq!(server.exported(&to, gone), None);
        assert_eq!(server.exported(&to, kept).as_deref(), Some("kept"));
        assert_eq!(done.meetings, 1);
    }

    #[test]
    fn a_meeting_withdrawn_after_its_file_was_copied_is_not_in_it() {
        let server = Server::new();
        let gone = server.share(Id::random().unwrap(), 1, "to be withdrawn");
        let (to, done) = server.export(|| {}, || server.withdraw(gone));
        assert_eq!(server.exported(&to, gone), None);
        assert_eq!((done.projects, done.meetings), (1, 0));
        // Its folder held nothing else.
        assert!(!to.join("projects").join(server.project.to_string()).exists());
    }

    /// The links between meetings are said (#47), and none to one that is not in the export.
    #[test]
    fn linked_meetings_name_each_other_unless_one_was_withdrawn_meanwhile() {
        let server = Server::new();
        let [one, other] = server.linked();
        let (to, _) = server.export(|| {}, || {});
        let listed = fs::read_to_string(to.join("export.json")).unwrap();
        assert!(listed.contains(&format!("\"same_as\":[\"{one}\"]")) && listed.contains(&format!("\"same_as\":[\"{other}\"]")), "{listed}");
        for after_the_copy in [false, true] {
            let server = Server::new();
            let [gone, kept] = server.linked();
            let withdraw = || server.withdraw(gone);
            let (to, _) = if after_the_copy { server.export(|| {}, withdraw) } else { server.export(withdraw, || {}) };
            // The id of the one withdrawn is nowhere in the list.
            assert_eq!(server.exported(&to, gone), None);
            assert!(server.exported(&to, kept).is_some());
        }
    }

    /// What no longer overlaps is not said to be the same, and what now does is (#47). A meeting that moved stays
    /// in the export where it was, and is linked to none of the project it went to.
    #[test]
    fn a_meeting_updated_meanwhile_names_those_it_is_now_linked_to() {
        let (hour, none) = (Some(3_600_000), Some(0));
        for after_the_copy in [false, true] {
            let server = Server::new();
            let there = server.other_project("Lynx");
            let ids = [(); 3].map(|()| Id::random().unwrap());
            let [leaves, comes, goes] = ids;
            let stays = server.share_of(Id::random().unwrap(), 1, "stays", hour);
            let [left, came, gone] =
                [(leaves, hour), (comes, none), (goes, hour)].map(|(id, lasted)| server.share_of(id, 1, &id.to_string(), lasted));
            let elsewhere = server.share_in(there, Id::random().unwrap(), 1, "elsewhere", hour);
            let change = || {
                server.share_of(leaves, 2, "has left", none);
                server.share_of(comes, 2, "has come", hour);
                server.move_to(gone, there);
                server.share_in(there, goes, 2, "has gone", hour);
            };
            let (to, _) = if after_the_copy { server.export(|| {}, change) } else { server.export(change, || {}) };
            let listed = fs::read_to_string(to.join("export.json")).unwrap();
            let same_as = |entry: Id| {
                let line = listed.lines().find(|line| line.contains(&format!("\"entry_id\":\"{entry}\""))).unwrap();
                line.split("\"same_as\":").nth(1).unwrap().split(']').next().unwrap().to_owned() + "]"
            };
            let found = [stays, left, came, gone, elsewhere].map(same_as);
            let expected = [format!("[\"{came}\"]"), "[]".into(), format!("[\"{stays}\"]"), "[]".into(), "[]".into()];
            assert_eq!(found, expected, "after the copy: {after_the_copy}");
        }
    }

    #[test]
    fn a_meeting_updated_meanwhile_is_exported_as_it_is_now() {
        for after_the_copy in [false, true] {
            let server = Server::new();
            let share_id = Id::random().unwrap();
            let entry = server.share(share_id, 1, "first");
            let update = || {
                server.share(share_id, 2, "second");
            };
            let (to, _) = if after_the_copy { server.export(|| {}, update) } else { server.export(update, || {}) };
            assert_eq!(server.exported(&to, entry).as_deref(), Some("second"), "after the copy: {after_the_copy}");
            let listed = fs::read_to_string(to.join("export.json")).unwrap();
            assert!(listed.contains(&format!("\"exported_at\":\"{}\"", Time::from_millis(2).rfc3339())), "{listed}");
        }
    }

    #[test]
    fn a_template_is_exported_as_it_is_now() {
        for (after_the_copy, deleted) in [(false, false), (true, false), (false, true), (true, true)] {
            let server = Server::new();
            server.give_template("the first context");
            let change = || if deleted { server.delete_project() } else { server.give_template("the second context") };
            let (to, _) = if after_the_copy { server.export(|| {}, change) } else { server.export(change, || {}) };
            let path = file_path(server.project, FileOf::Template(server.project));
            let listed = fs::read_to_string(to.join("export.json")).unwrap();
            assert_eq!(listed.contains(&format!("\"template\":\"{path}\"")), !deleted, "{listed}");
            let file = fs::read_to_string(to.join(path)).ok();
            assert_eq!(file.as_deref(), (!deleted).then_some("the second context"), "after the copy: {after_the_copy}");
        }
    }

    #[test]
    fn a_project_deleted_meanwhile_is_not_in_it() {
        for after_the_copy in [false, true] {
            let server = Server::new();
            let entry = server.share(Id::random().unwrap(), 1, "minutes");
            let delete = || {
                server.store.transaction(Time::now(), |tx| tx.authorize(&server.ada, server.project, Right::Manage)?.delete()).unwrap();
            };
            let (to, done) = if after_the_copy { server.export(|| {}, delete) } else { server.export(delete, || {}) };
            assert_eq!((done.projects, done.meetings), (0, 0), "after the copy: {after_the_copy}");
            assert_eq!(server.exported(&to, entry), None);
            assert!(!fs::read_to_string(to.join("export.json")).unwrap().contains(&server.project.to_string()));
            assert!(!to.join("projects").join(server.project.to_string()).exists());
        }
    }

    /// A meeting that stays on the server all along is in the export, wherever it goes meanwhile and whatever
    /// becomes of the project it leaves.
    #[test]
    fn a_meeting_moved_meanwhile_is_in_it() {
        /// How the meeting travels, from the project of the server to one that was there before.
        type Route = fn(&Server, Id, Id);
        let routes: [(&str, Route); 4] = [
            ("to a project that was there", |server, entry, there| server.move_to(entry, there)),
            ("to a new project", |server, entry, _| server.move_to(entry, server.other_project("Ocelot"))),
            ("twice", |server, entry, there| {
                server.move_to(entry, there);
                server.move_to(entry, server.other_project("Ocelot"));
            }),
            ("there and back", |server, entry, there| {
                server.move_to(entry, there);
                server.move_to(entry, server.project);
            }),
        ];
        for (route, travel) in routes {
            for (after_the_copy, deleted) in [(false, false), (true, false), (false, true), (true, true)] {
                let back = route == "there and back";
                if back && deleted {
                    continue;
                }
                let server = Server::new();
                let there = server.other_project("Lynx");
                server.give_template("the context");
                let moved = server.share(Id::random().unwrap(), 1, "moved");
                let stayed = server.share(Id::random().unwrap(), 1, "stayed");
                let change = || {
                    travel(&server, moved, there);
                    if deleted {
                        server.delete_project();
                    }
                };
                let (to, done) = if after_the_copy { server.export(|| {}, change) } else { server.export(change, || {}) };
                let what = format!("{route}, after the copy: {after_the_copy}, project deleted: {deleted}");
                assert_eq!(server.exported(&to, moved).as_deref(), Some("moved"), "{what}");
                assert_eq!(server.exported(&to, stayed).as_deref(), (!deleted).then_some("stayed"), "{what}");
                assert_eq!((done.projects, done.meetings), (2, if deleted { 1 } else { 2 }), "{what}");
                // What was deleted with the project is not in it.
                let template = file_path(server.project, FileOf::Template(server.project));
                let listed = fs::read_to_string(to.join("export.json")).unwrap();
                assert_eq!((listed.contains(&template), to.join(&template).exists()), (!deleted, !deleted), "{what}");
            }
        }
    }

    /// The project that a meeting came from is deleted, and then the meeting is withdrawn: nothing is left to export.
    #[test]
    fn a_meeting_moved_then_withdrawn_is_not_in_it() {
        for after_the_copy in [false, true] {
            let server = Server::new();
            let entry = server.share(Id::random().unwrap(), 1, "minutes");
            let change = || {
                server.move_to(entry, server.other_project("Ocelot"));
                server.delete_project();
                server.withdraw(entry);
            };
            let (to, done) = if after_the_copy { server.export(|| {}, change) } else { server.export(change, || {}) };
            assert_eq!((done.projects, done.meetings), (0, 0), "after the copy: {after_the_copy}");
            assert_eq!(server.exported(&to, entry), None);
            assert!(!to.join("projects").join(server.project.to_string()).exists());
        }
    }
}
