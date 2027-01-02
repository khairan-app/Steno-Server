//! Moving an entry to another project: who may, where, and what each project is told.
#![cfg(test)]

mod common;

use common::*;
use khairan_server_store::{Actor, Error, Id, Limit, Right, Role, StorageLimits, Wanted};

/// Another project, where Bob contributes and Dan reads; Ada owns it unless somebody else does.
struct Other<'a> {
    o: &'a Orbis,
    id: Id,
}

impl<'a> Other<'a> {
    fn new(o: &'a Orbis, owner: &Actor) -> Self {
        let id = o
            .store
            .transaction(at(2), |tx| {
                let project = tx.create_project(owner, "Ocelot")?.project();
                for (who, role) in [(o.bob, Role::Contributor), (o.dan, Role::Reader)] {
                    tx.authorize(owner, project, Right::Manage)?.grant(who.person, role)?;
                }
                Ok(project)
            })
            .unwrap();
        Self { o, id }
    }

    fn take(&self, who: &Actor, entry: Id) -> Result<(), Error> {
        self.take_if(who, entry, true)
    }

    fn take_if(&self, who: &Actor, entry: Id, title_enters: bool) -> Result<(), Error> {
        self.o.store.transaction(at(7), |tx| {
            let to = || tx.authorize(who, self.id, Right::Contribute);
            tx.authorize_entry(who, entry, Right::Read)?.move_to(entry, &to()?, |_| Ok(title_enters))
        })
    }

    fn holds(&self, entry: Id) -> bool {
        let project: String = raw(&self.o.tmp.data())
            .query_row("SELECT project_id FROM shared_meeting WHERE id = ?1", [entry.to_string()], |r| r.get(0))
            .unwrap();
        project == self.id.to_string()
    }
}

#[test]
fn an_entry_moves_with_its_file_its_id_and_who_shared_it() {
    let o = Orbis::new();
    let other = Other::new(&o, &o.ada);
    let share_id = Id::random().unwrap();
    let shared = o.share(&o.bob, share_id, 1, "minutes").unwrap();
    let listed = |project| {
        o.store
            .transaction(at(8), |tx| tx.authorize(&o.ada, project, Right::Read)?.meetings())
            .unwrap()
            .into_iter()
            .map(|m| (m.id, m.share_id, m.file, m.exported_at, m.shared_by))
            .collect::<Vec<_>>()
    };
    let before = listed(o.project);
    other.take(&o.bob, shared.id).unwrap();
    assert_eq!((listed(o.project), listed(other.id)), (vec![], before));
    assert_eq!(o.files(), [shared.file.to_string()]);
    // The rights are now those of the project it is in.
    assert!(matches!(o.read(&o.cleo, shared.id), Err(Error::NotFound)));
    assert_eq!(o.read(&o.dan, shared.id).unwrap(), b"minutes");
    // There already: nothing more is written.
    let events_before = events(&o.store).len();
    other.take(&o.bob, shared.id).unwrap();
    assert_eq!(events(&o.store).len(), events_before);
}

/// Each project's owners read that it left, or came, and not where: Ada and Dan do not know of each other's.
#[test]
fn each_project_is_told_and_neither_names_the_other() {
    let o = Orbis::new();
    let other = Other::new(&o, &o.zoe);
    let shared = o.share(&o.bob, Id::random().unwrap(), 1, "minutes").unwrap();
    other.take(&o.bob, shared.id).unwrap();
    for (owner, project, unknown, action) in
        [(&o.ada, o.project, other.id, "meeting_moved_out"), (&o.zoe, other.id, o.project, "meeting_moved_in")]
    {
        let log = o.store.transaction(at(8), |tx| tx.authorize(owner, project, Right::Manage)?.log(None, &Wanted::default())).unwrap();
        let event = log.events.iter().find(|event| event.action.starts_with("meeting_moved")).unwrap();
        assert_eq!(event.action, action);
        assert_eq!((event.by.as_ref().unwrap().id, event.meeting.as_ref().unwrap().id), (o.bob.person, shared.id));
        assert!(event.person.is_none());
        assert!(!format!("{:?}", log.events).contains(&unknown.to_string()), "{:?}", log.events);
    }
}

#[test]
fn only_who_shared_it_moves_it_or_an_owner_once_they_left() {
    let o = Orbis::new();
    let other = Other::new(&o, &o.ada);
    let shared = o.share(&o.bob, Id::random().unwrap(), 1, "minutes").unwrap();
    o.store.transaction(at(6), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.grant(o.zoe.person, Role::Contributor)).unwrap();
    o.store.transaction(at(6), |tx| tx.authorize(&o.ada, other.id, Right::Manage)?.grant(o.zoe.person, Role::Contributor)).unwrap();
    for (who, refused) in [(&o.ada, "shared by someone else"), (&o.zoe, "shared by someone else"), (&o.dan, "not found")] {
        assert_eq!(other.take(who, shared.id).unwrap_err().to_string(), refused);
    }
    o.close_account(&o.bob);
    assert!(matches!(other.take(&o.zoe, shared.id), Err(Error::NotYours)), "a contributor takes nothing over");
    other.take(&o.ada, shared.id).unwrap();
    assert_audited(
        &o.store,
        &[("action", "meeting_moved_in"), ("person", &o.bob.person.to_string()), ("actor", &o.ada.person.to_string())],
    );
}

/// Bob is a reader where it is, and may still take away what he shared.
#[test]
fn who_was_made_a_reader_may_still_move_what_they_shared() {
    let o = Orbis::new();
    let other = Other::new(&o, &o.ada);
    let shared = o.share(&o.bob, Id::random().unwrap(), 1, "minutes").unwrap();
    o.store.transaction(at(6), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.grant(o.bob.person, Role::Reader)).unwrap();
    other.take(&o.bob, shared.id).unwrap();
}

#[test]
fn a_target_one_cannot_add_to_takes_nothing() {
    let o = Orbis::new();
    let shared = o.share(&o.bob, Id::random().unwrap(), 1, "minutes").unwrap();
    let other = Other::new(&o, &o.ada);
    let role = |role| o.store.transaction(at(6), |tx| tx.authorize(&o.ada, other.id, Right::Manage)?.grant(o.bob.person, role)).unwrap();
    let archived = |project, archived: bool| {
        o.store
            .transaction(at(6), |tx| {
                let proof = tx.authorize(&o.ada, project, Right::Manage)?;
                if archived { proof.archive() } else { proof.reopen() }
            })
            .unwrap();
    };
    let stays = |refused: Result<(), Error>| {
        assert!(!other.holds(shared.id));
        refused.unwrap_err()
    };
    role(Role::Reader);
    assert!(matches!(stays(other.take(&o.bob, shared.id)), Error::Forbidden));
    o.store.transaction(at(6), |tx| tx.authorize(&o.ada, other.id, Right::Manage)?.remove(o.bob.person)).unwrap();
    assert!(matches!(stays(other.take(&o.bob, shared.id)), Error::NotFound), "as a project that does not exist");
    let nowhere = Other { o: &o, id: Id::random().unwrap() };
    assert!(matches!(nowhere.take(&o.bob, shared.id), Err(Error::NotFound)));
    role(Role::Contributor);
    archived(other.id, true);
    assert!(matches!(stays(other.take(&o.bob, shared.id)), Error::Archived));
    archived(other.id, false);
    let before = events(&o.store).len();
    assert!(matches!(stays(other.take_if(&o.bob, shared.id, false)), Error::ExcludedTitle));
    assert_eq!(events(&o.store).len(), before);
    // Out of an archived project, it goes; and it does not come back.
    archived(o.project, true);
    other.take(&o.bob, shared.id).unwrap();
    assert!(matches!(Other { o: &o, id: o.project }.take(&o.bob, shared.id), Err(Error::Archived)));
}

#[test]
fn a_target_that_is_full_takes_nothing() {
    let mut o = Orbis::new();
    o.store.limit_storage(StorageLimits { project: Some(10), person: Some(15), server: Some(15) });
    let [first, second] = [(); 2].map(|()| o.share(&o.bob, Id::random().unwrap(), 1, "7 bytes").map(|shared| shared.id));
    assert!(matches!(second, Err(Error::StorageFull(Limit::Project))));
    let first = first.unwrap();
    let other = Other::new(&o, &o.ada);
    // At the limit of the person and the server, it moves: neither holds more for it.
    other.take(&o.bob, first).unwrap();
    let second = o.share(&o.bob, Id::random().unwrap(), 1, "7 more.").unwrap().id;
    assert!(matches!(other.take(&o.bob, second), Err(Error::StorageFull(Limit::Project))));
    // One that is there already is not weighed again, whatever the limit has become.
    o.store.limit_storage(StorageLimits { project: Some(1), ..StorageLimits::default() });
    Other { o: &o, id: o.project }.take(&o.bob, second).unwrap();

    o.store.limit_storage(StorageLimits::default());
    let other = Other::new(&o, &o.ada);
    raw(&o.tmp.data())
        .execute_batch(&format!(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000)
             INSERT INTO shared_meeting SELECT printf('10000000-0000-4000-8000-%012d', i), printf('20000000-0000-4000-8000-%012d', i),
                    '{}', '{}', '{}', 0, 0, 0, 0, NULL, NULL, NULL FROM n;",
            o.ada.person,
            other.id,
            "0".repeat(64),
        ))
        .unwrap();
    assert!(matches!(other.take(&o.bob, second), Err(Error::LimitReached)));
}
