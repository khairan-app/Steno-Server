//! A whole project shared in one file: all of it or nothing, and the template it brings.
#![cfg(test)]

mod common;

use std::cell::Cell;
use std::os::unix::fs::PermissionsExt as _;

use common::*;
use khairan_server_store::{
    Actor, CheckedMeeting, CheckedProject, Error, FileHash, Id, Limit, Operator, Right, Role, SharedProject, Status, StorageLimits, Store,
    Time, restore,
};

fn template(text: &str) -> Vec<u8> {
    format!("template: {text}").into_bytes()
}

fn project(text: &str, meetings: Vec<CheckedMeeting>) -> CheckedProject {
    CheckedProject::for_tests(template(text), meetings)
}

fn ids<const N: usize>() -> [Id; N] {
    [(); N].map(|()| Id::random().unwrap())
}

impl Orbis {
    fn share_project(&self, who: &Actor, file: &CheckedProject) -> Result<SharedProject, Error> {
        self.store.share_project(|| at(3), who, self.project, file)
    }

    fn template(&self, who: &Actor) -> Result<Vec<u8>, Error> {
        let (hash, file) = self.store.read_template_file(at(4), who, self.project)?;
        let bytes = std::io::read_to_string(file).unwrap().into_bytes();
        assert_eq!(hash, FileHash::of(&bytes));
        Ok(bytes)
    }

    /// Entries, templates, files on the disk whole or not, and events.
    fn kept(&self) -> [i64; 4] {
        let count = |sql: &str| raw(&self.tmp.data()).query_row(sql, [], |r| r.get(0)).unwrap();
        [
            count("SELECT count(*) FROM shared_meeting"),
            count("SELECT count(*) FROM project_template"),
            i64::try_from(self.files().len()).unwrap(),
            count("SELECT count(*) FROM audit_event"),
        ]
    }

    fn actions(&self, after: usize) -> Vec<String> {
        let action = |line: &String| line.split("\"action\":\"").nth(1).unwrap().split('"').next().unwrap().to_owned();
        events(&self.store).iter().skip(after).map(action).collect()
    }
}

#[test]
fn a_project_is_shared_as_if_its_meetings_were_sent_one_by_one() {
    let o = Orbis::new();
    let [a, b, c] = ids();
    let alone = o.share(&o.bob, a, 1, "a").unwrap();
    let adas = o.share(&o.ada, b, 1, "b as Ada has it").unwrap();
    let before = events(&o.store).len();
    let sent = project("bob's", vec![file(c, 2, "c"), file(a, 1, "a"), file(b, 2, "b")]);
    let shared = o.share_project(&o.bob, &sent).unwrap();
    assert!(!shared.template_taken);
    let said: Vec<_> = shared.meetings.iter().map(|m| (m.share_id, m.status)).collect();
    assert_eq!(said, [(c, Status::Created), (a, Status::Unchanged), (b, Status::Created)], "in the order of the file");
    assert_eq!((shared.meetings[1].id, shared.meetings[1].file), (alone.id, alone.file));
    assert_eq!(shared.meetings[2].same_as, [adas.id]);
    assert!(shared.meetings[0].same_as.is_empty());
    assert_eq!(o.actions(before), ["meeting_shared", "meeting_unchanged", "meeting_shared"]);

    // A later one updates, and a meeting that is not in it stays.
    let later = project("bob's", vec![file(a, 5, "a, corrected"), file(c, 5, "c, corrected")]);
    let shared = o.share_project(&o.bob, &later).unwrap();
    assert!(shared.meetings.iter().all(|m| m.status == Status::Updated));
    assert_eq!(o.read(&o.cleo, alone.id).unwrap(), b"a, corrected");
    assert_eq!(o.kept()[..3], [4, 0, 4], "the former files are gone");
    // What one may do with an entry does not depend on how it came.
    o.withdraw(&o.bob, shared.meetings[1].id).unwrap();
}

#[test]
fn a_project_is_taken_whole_or_refused_whole() {
    let o = Orbis::new();
    let [old, new, elsewhere, other] = ids();
    o.share(&o.bob, old, 5, "already here").unwrap();
    o.store.transaction(at(3), |tx| tx.create_project(&o.bob, "Ocelot")?.share(&file(elsewhere, 1, "in Ocelot"))).unwrap();
    let kept = o.kept();
    let refused = |who: &Actor, meetings: Vec<CheckedMeeting>| {
        let refused = o.share_project(who, &project("new", meetings)).unwrap_err();
        assert_eq!(o.kept(), kept, "{refused:?}");
        refused
    };
    // The last of them is at fault, and so is the first.
    assert!(matches!(refused(&o.bob, vec![file(new, 9, "new"), file(old, 5, "another text")]), Error::Outdated));
    assert!(matches!(refused(&o.bob, vec![file(new, 9, "new"), file(elsewhere, 9, "moved")]), Error::Conflict));
    assert!(matches!(refused(&o.bob, vec![file(elsewhere, 9, "moved"), file(new, 9, "new")]), Error::Conflict));
    assert!(matches!(refused(&o.cleo, vec![file(new, 9, "new")]), Error::Forbidden));
    assert!(matches!(refused(&o.dan, vec![file(new, 9, "new")]), Error::NotFound));
    assert!(matches!(refused(&o.zoe, vec![]), Error::NotFound), "an administrator is nobody to the project");

    // Two places are left, for three.
    raw(&o.tmp.data())
        .execute_batch(&format!(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1997)
             INSERT INTO shared_meeting SELECT printf('10000000-0000-4000-8000-%012d', i), printf('20000000-0000-4000-8000-%012d', i),
                    '{}', '{}', '{}', 0, 0, 0, 0, NULL, NULL FROM n;",
            o.ada.person,
            o.project,
            FileHash::of(b"already here"),
        ))
        .unwrap();
    let kept = o.kept();
    let three = [new, other, Id::random().unwrap()].map(|id| file(id, 9, &id.to_string()));
    assert!(matches!(o.share_project(&o.bob, &project("new", three.into())), Err(Error::LimitReached)));
    assert_eq!(o.kept(), kept);
    // What is there is updated all the same, with two more.
    let fits = vec![file(new, 9, "new"), file(old, 9, "corrected"), file(other, 9, "other")];
    assert_eq!(o.share_project(&o.bob, &project("new", fits)).unwrap().meetings.len(), 3);
}

/// The limits count what the file adds as a whole, whatever the order of its meetings; the disk, each file.
#[test]
fn a_project_past_a_limit_or_a_full_disk_leaves_nothing() {
    let [a, b] = ids();
    let limit = |project, person, server| StorageLimits { project, person, server };
    for (limits, which) in [
        (limit(Some(25), None, None), Limit::Project),
        (limit(None, Some(25), None), Limit::Person),
        (limit(None, None, Some(25)), Limit::Server),
    ] {
        let mut o = Orbis::new();
        o.store.limit_storage(limits);
        o.share(&o.bob, a, 1, &"x".repeat(20)).unwrap();
        let kept = o.kept();
        for meetings in
            [[file(a, 2, &"y".repeat(10)), file(b, 2, &"z".repeat(16))], [file(b, 2, &"z".repeat(16)), file(a, 2, &"y".repeat(10))]]
        {
            let refused = o.share_project(&o.bob, &project("t", meetings.into()));
            assert!(matches!(refused, Err(Error::StorageFull(found)) if found == which), "{refused:?}");
            assert_eq!(o.kept(), kept);
        }
        // One byte less, and it is taken: the new one fits where the other made room.
        for meetings in [[file(b, 2, &"z".repeat(15)), file(a, 2, &"y".repeat(10))]] {
            o.share_project(&o.bob, &project("t", meetings.into())).unwrap();
        }
        // The template counts in none of them.
        assert!(o.share_project(&o.ada, &project(&"long ".repeat(100), vec![])).unwrap().template_taken);
    }
    let mut o = Orbis::new();
    o.store.keep_free_for_tests(u64::MAX);
    let kept = o.kept();
    for meetings in [vec![file(a, 1, "a")], vec![]] {
        assert!(matches!(o.share_project(&o.ada, &project("t", meetings)), Err(Error::NoRoom)));
        assert_eq!(o.kept(), kept);
    }
}

/// The files are written between two transactions: what changes meanwhile counts, and nothing of them stays.
#[test]
fn what_changes_while_the_files_are_written_counts() {
    let while_writing = |change: &dyn Fn(&Orbis, Id)| {
        let o = Orbis::new();
        let [a, b] = ids();
        o.share(&o.ada, a, 1, "a").unwrap();
        let (kept, asked) = (Cell::new([0; 4]), Cell::new(0));
        let clock = || {
            asked.set(asked.get() + 1);
            if asked.get() == 2 {
                assert!(o.files().iter().filter(|name| name.starts_with("tmp-")).count() == 2, "{:?}", o.files());
                change(&o, a);
                kept.set(o.kept());
            }
            at(3)
        };
        // Unchanged when it is first looked at, so it is not written.
        let sent = project("new", vec![file(a, 1, "a"), file(b, 1, "b")]);
        let shared = o.store.share_project(clock, &o.ada, o.project, &sent);
        (o, shared, kept.get(), [a, b])
    };
    type Change = fn(&Orbis, Id);
    let refusals: [(Change, fn(&Error) -> bool); 3] = [
        (|o, _| give(o, Role::Reader), |e| matches!(e, Error::Forbidden)),
        (|o, _| remove(o), |e| matches!(e, Error::NotFound)),
        (|o, _| archive(o), |e| matches!(e, Error::Archived)),
    ];
    for (change, expected) in refusals {
        let (o, shared, mut kept, _) = while_writing(&|o, a| change(o, a));
        assert!(expected(shared.as_ref().unwrap_err()), "{shared:?}");
        kept[2] -= 2;
        assert_eq!(o.kept(), kept, "not even the files written beside");
    }
    // No longer an owner: the meetings are shared and the template stays as it was.
    let (o, shared, ..) = while_writing(&|o, _| give(o, Role::Contributor));
    assert!(!shared.unwrap().template_taken);
    assert_eq!(o.kept()[..3], [2, 0, 2]);
    // Withdrawn meanwhile: it is shared again, from the file that was sent.
    let (o, shared, _, [a, _]) = while_writing(&|o, a| {
        let entry: String = raw(&o.tmp.data()).query_row("SELECT id FROM shared_meeting", [], |r| r.get(0)).unwrap();
        assert!(!a.to_string().is_empty());
        o.withdraw(&o.ada, Id::parse(&entry).unwrap()).unwrap();
    });
    let shared = shared.unwrap();
    assert_eq!((shared.meetings[0].share_id, shared.meetings[0].status), (a, Status::Created));
    assert_eq!(o.read(&o.cleo, shared.meetings[0].id).unwrap(), b"a");
    assert_eq!(o.kept()[..3], [2, 1, 3]);
}

/// Bob owns the project too, and changes what Ada may do there.
fn by_bob(o: &Orbis, work: impl FnOnce(khairan_server_store::Proof<'_>) -> Result<(), Error>) {
    o.store
        .transaction(at(3), |tx| tx.administrator(&o.zoe)?.grant(o.project, o.bob.person, Role::Owner, false))
        .and_then(|()| o.store.transaction(at(3), |tx| work(tx.authorize(&o.bob, o.project, Right::Manage)?)))
        .unwrap();
}

fn give(o: &Orbis, role: Role) {
    by_bob(o, |project| project.grant(o.ada.person, role));
}

fn remove(o: &Orbis) {
    by_bob(o, |project| project.remove(o.ada.person));
}

fn archive(o: &Orbis) {
    by_bob(o, |project| project.archive());
}

/// The project's base context goes to the AI of everybody who subscribes: it is the owners' (#105).
#[test]
fn contributor_cannot_replace_template() {
    for o in Orbis::both() {
        let [a] = ids();
        assert!(matches!(o.template(&o.cleo), Err(Error::NotFound)));
        assert!(!o.share_project(&o.bob, &project("Bob's", vec![])).unwrap().template_taken);
        assert!(matches!(o.template(&o.cleo), Err(Error::NotFound)), "nor set one where there is none");
        let before = events(&o.store).len();
        assert!(o.share_project(&o.ada, &project("Ada's", vec![])).unwrap().template_taken);
        assert_eq!(o.actions(before), ["template_taken"]);
        assert_audited(&o.store, &[("actor", &o.ada.person.to_string()), ("project", &o.project.to_string())]);

        let before = events(&o.store).len();
        let shared = o.share_project(&o.bob, &project("Bob's", vec![file(a, 1, "a")])).unwrap();
        assert_eq!((shared.template_taken, shared.meetings.len()), (false, 1));
        assert_eq!(o.actions(before), ["meeting_shared"]);
        assert_eq!(o.template(&o.cleo).unwrap(), template("Ada's"));
        // Another owner's replaces it, and the former file goes.
        by_bob(&o, |_| Ok(()));
        assert!(o.share_project(&o.bob, &project("Bob's", vec![])).unwrap().template_taken);
        assert_eq!(o.template(&o.cleo).unwrap(), template("Bob's"));
        assert_eq!(o.files().len(), 2);
    }
}

#[test]
fn a_template_is_read_by_the_members_and_each_read_is_an_event() {
    for o in Orbis::both() {
        o.share_project(&o.ada, &project("Ada's", vec![])).unwrap();
        for who in [&o.ada, &o.bob, &o.cleo] {
            assert_eq!(o.template(who).unwrap(), template("Ada's"));
            let (person, project) = (who.person.to_string(), o.project.to_string());
            assert_audited(&o.store, &[("action", "template_fetched"), ("actor", &person), ("project", &project)]);
        }
        let before = events(&o.store).len();
        for who in [&o.dan, &o.zoe] {
            assert!(matches!(o.template(who), Err(Error::NotFound)));
        }
        o.store.transaction(at(4), |tx| tx.authorize(&o.cleo, o.project, Right::Read)?.template()).unwrap();
        assert_eq!(events(&o.store).len(), before, "what it is, without its content, is no read");
    }
}

#[test]
fn an_archived_project_takes_no_project_file() {
    let o = Orbis::new();
    o.share_project(&o.ada, &project("Ada's", vec![])).unwrap();
    o.store.transaction(at(3), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.archive()).unwrap();
    let kept = o.kept();
    for meetings in [vec![], vec![file(Id::random().unwrap(), 1, "a")]] {
        assert!(matches!(o.share_project(&o.ada, &project("later", meetings)), Err(Error::Archived)));
    }
    assert_eq!(o.kept(), kept);
    assert_eq!(o.template(&o.cleo).unwrap(), template("Ada's"), "it is read as before");
}

#[test]
fn a_template_goes_with_its_project_and_is_in_a_backup() {
    let o = Orbis::new();
    o.share_project(&o.ada, &project("Ada's", vec![file(Id::random().unwrap(), 1, "a")])).unwrap();
    let (backup, back) = (o.tmp.0.join("backup"), TempDir::new());
    let operator = Operator::open(&o.tmp.data()).unwrap();
    assert_eq!(operator.check().unwrap(), []);
    operator.backup(at(5), &backup).unwrap();
    o.store.transaction(at(6), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.delete()).unwrap();
    assert!(o.files().is_empty());
    assert_eq!(o.kept()[..2], [0, 0]);

    std::fs::create_dir(back.data()).unwrap();
    std::fs::set_permissions(back.data(), std::fs::Permissions::from_mode(0o700)).unwrap();
    restore(at(7), &backup, &back.data()).unwrap();
    let store = Store::open(&back.data()).unwrap();
    let cleo = store.authenticate(at(8), &sign_in(&store, "cleo").1.access_token).unwrap();
    let (_, file) = store.read_template_file(at(8), &cleo, o.project).unwrap();
    assert_eq!(std::io::read_to_string(file).unwrap().into_bytes(), template("Ada's"));

    // What is missing of a backup, or altered, is said by what it was.
    let path = backup.join("files").join(FileHash::of(&template("Ada's")).to_string());
    std::fs::write(&path, b"something else").unwrap();
    let said =
        |folder: &std::path::Path| khairan_server_store::check_backup(folder).unwrap().iter().map(ToString::to_string).collect::<Vec<_>>();
    assert_eq!(said(&backup), [format!("template of project {}: the file does not match its hash", o.project)]);
    std::fs::remove_file(path).unwrap();
    assert_eq!(said(&backup), [format!("template of project {}: the file is missing", o.project)]);
}

/// A start keeps the files that a template names, and what it says of when it was taken is the server's clock.
#[test]
fn a_restart_keeps_the_template() {
    let Orbis { tmp, store, project: id, ada, .. } = Orbis::new();
    store.share_project(Time::now, &ada, id, &project("Ada's", vec![])).unwrap();
    drop(store);
    let store = Store::open(&tmp.data()).unwrap();
    let (_, file) = store.read_template_file(at(8), &ada, id).unwrap();
    assert_eq!(std::io::read_to_string(file).unwrap().into_bytes(), template("Ada's"));
}
