//! Measures to run by hand, in a release build, on the kind of machine that matters:
//!
//! ```text
//! cargo test --release -p khairan-server-store measure -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Their figures are in docs/design.md, section 4.

use std::cell::RefCell;
use std::fs;
use std::iter;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use super::*;
use crate::audit::{Action, Record};

const PEOPLE: usize = 50;
/// The most one project holds.
const MEETINGS: usize = 2_000;
const RUN: Duration = Duration::from_secs(30);

struct Root(PathBuf);

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct World {
    root: Root,
    store: Store,
    people: Vec<Actor>,
    entries: Vec<Id>,
    owner: Actor,
    project: Id,
}

/// One project of [`MEETINGS`] meetings, each with a file of its own of `size` bytes, and
/// [`PEOPLE`] readers who subscribed to it.
fn world(size: usize) -> World {
    let root = Root(std::env::temp_dir().join(format!("khairan-measure-{}", Id::random().unwrap())));
    fs::create_dir(&root.0).unwrap();
    let store = Store::open(&root.0.join("data")).unwrap();
    let person = |subject: String| {
        let who = SignIn {
            issuer: "https://id.orbis.example",
            subject: &subject,
            name: &subject,
            email: None,
            device_name: "Khairan",
            administrator_by_group: None,
            project_creator: false,
            groups: &[],
        };
        let (_, tokens) = store.sign_in(Time::now(), &who, Duration::from_secs(3600)).unwrap();
        store.authenticate(Time::now(), &tokens.access_token).unwrap()
    };
    let owner = person("owner".to_owned());
    let people: Vec<Actor> = (0..PEOPLE).map(|n| person(format!("reader-{n}"))).collect();
    let project = store
        .transaction(Time::now(), |tx| {
            let project = tx.create_project(&owner, "Made-up")?.project();
            for reader in &people {
                tx.authorize(&owner, project, Right::Manage)?.grant(reader.person, Role::Reader)?;
                tx.authorize(reader, project, Right::Read)?.subscribe()?;
            }
            Ok(project)
        })
        .unwrap();
    // Written beside the store: sharing them one by one would time the disk, not the reads.
    let entries: Vec<(Id, FileHash)> = (0..MEETINGS)
        .map(|n| {
            let mut bytes = format!("made-up minutes {n} ").into_bytes();
            bytes.resize(size, b'x');
            let hash = FileHash::of(&bytes);
            fs::write(root.0.join("data").join("files").join(hash.to_string()), bytes).unwrap();
            (Id::random().unwrap(), hash)
        })
        .collect();
    store
        .transaction(Time::now(), |tx| {
            for (id, hash) in &entries {
                tx.db.execute(
                    "INSERT INTO shared_meeting (id, share_id, shared_by, project_id, file_hash, exported_at, uploaded_at, transcript, size)
                     VALUES (?1, ?1, ?2, ?3, ?4, 0, 0, 0, 0)",
                    rusqlite::params![id, owner.person, project, hash],
                )?;
            }
            Ok(())
        })
        .unwrap();
    let entries = entries.into_iter().map(|(id, _)| id).collect();
    World { root, store, people, entries, owner, project }
}

/// One read as the API makes it, with the time it waited for the write lock.
fn read(world: &World, who: &Actor, entry: Id) -> (Duration, Duration) {
    let start = Instant::now();
    let waited = world
        .store
        .transaction(Time::now(), |tx| {
            let waited = start.elapsed();
            tx.authorize_entry(who, entry, Right::Read)?.fetch(entry)?;
            Ok(waited)
        })
        .unwrap();
    (start.elapsed(), waited)
}

fn at(sorted: &[Duration], percent: usize) -> Duration {
    sorted[(sorted.len() * percent / 100).min(sorted.len() - 1)]
}

#[test]
#[ignore = "a measure, run by hand in a release build"]
fn fifty_people_receive_two_thousand_meetings_while_others_ask_for_their_manifest() {
    let world = world(1_000);
    let stop = AtomicBool::new(false);
    let start = Instant::now();
    let (reads, manifests) = thread::scope(|scope| {
        let readers: Vec<_> = world
            .people
            .iter()
            .enumerate()
            .map(|(n, who)| {
                let (world, stop) = (&world, &stop);
                scope.spawn(move || {
                    let mut taken = Vec::new();
                    for entry in world.entries.iter().cycle().skip(n * 40) {
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
                        taken.push(read(world, who, *entry));
                    }
                    taken
                })
            })
            .collect();
        // Five of them ask for their manifest too, ten times a second.
        let askers: Vec<_> = world.people[..5]
            .iter()
            .map(|who| {
                let (world, stop) = (&world, &stop);
                scope.spawn(move || {
                    let mut taken = Vec::new();
                    while !stop.load(Ordering::Relaxed) {
                        let start = Instant::now();
                        let listed = world.store.transaction(Time::now(), |tx| {
                            tx.subscribed_projects(who)?.iter().map(|p| Ok(p.meetings()?.len())).collect::<Result<Vec<_>, Error>>()
                        });
                        assert_eq!(listed.unwrap(), [MEETINGS]);
                        taken.push(start.elapsed());
                        thread::sleep(Duration::from_millis(100));
                    }
                    taken
                })
            })
            .collect();
        thread::sleep(RUN);
        stop.store(true, Ordering::Relaxed);
        let reads: Vec<(Duration, Duration)> = readers.into_iter().flat_map(|t| t.join().unwrap()).collect();
        let manifests: Vec<Duration> = askers.into_iter().flat_map(|t| t.join().unwrap()).collect();
        (reads, manifests)
    });
    let ran = start.elapsed();
    let (mut latencies, mut waits): (Vec<_>, Vec<_>) = reads.iter().copied().unzip();
    let mut manifests = manifests;
    latencies.sort_unstable();
    waits.sort_unstable();
    manifests.sort_unstable();
    let rate = reads.len() as f64 / ran.as_secs_f64();
    let waited: Duration = waits.iter().sum();
    let total: Duration = latencies.iter().sum();
    println!("{} reads in {ran:?}: {rate:.0} a second", reads.len());
    println!("  the {} of the first sync would take {:.0} s", PEOPLE * MEETINGS, (PEOPLE * MEETINGS) as f64 / rate);
    println!("  a read: median {:?}, 99th percentile {:?}, longest {:?}", at(&latencies, 50), at(&latencies, 99), at(&latencies, 100));
    println!(
        "  waiting for the write lock: median {:?}, 99th percentile {:?}, {:.0} % of all the time of the reads",
        at(&waits, 50),
        at(&waits, 99),
        100.0 * waited.as_secs_f64() / total.as_secs_f64()
    );
    println!("{} manifests: median {:?}, 99th percentile {:?}", manifests.len(), at(&manifests, 50), at(&manifests, 99));
    assert!(matches!(world.store.verify_audit().unwrap(), Verification::Intact { .. }));
}

#[test]
#[ignore = "a measure, run by hand in a release build"]
fn how_long_the_server_waits_while_it_is_backed_up() {
    let world = world(50_000);
    let longest = |backup: bool| {
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            let reader = scope.spawn(|| {
                let mut latencies = Vec::new();
                for entry in world.entries.iter().cycle() {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    latencies.push(read(&world, &world.people[0], *entry).0);
                }
                latencies.sort_unstable();
                (at(&latencies, 99), at(&latencies, 100))
            });
            let start = Instant::now();
            if backup {
                Operator::open(&world.root.0.join("data")).unwrap().backup(Time::now(), &world.root.0.join("backup")).unwrap();
            } else {
                thread::sleep(Duration::from_secs(10));
            }
            let took = start.elapsed();
            stop.store(true, Ordering::Relaxed);
            (took, reader.join().unwrap())
        })
    };
    let (_, (p99, max)) = longest(false);
    println!("without a backup: 99th percentile {p99:?}, longest {max:?}");
    let (took, (p99, max)) = longest(true);
    println!("during a backup of {MEETINGS} files of 50 kB, which took {took:?}: 99th percentile {p99:?}, longest {max:?}");
}

#[test]
#[ignore = "a measure, run by hand in a release build"]
fn how_long_a_project_of_two_thousand_meetings_takes_to_delete() {
    let world = world(50_000);
    let start = Instant::now();
    let mut committed = Duration::ZERO;
    world
        .store
        .transaction(Time::now(), |tx| {
            tx.authorize(&world.owner, world.project, Right::Manage)?.delete()?;
            committed = start.elapsed();
            Ok(())
        })
        .unwrap();
    let took = start.elapsed();
    println!("deleting {MEETINGS} files of 50 kB: {took:?} on the connection, {committed:?} of it before the commit");
    assert_eq!(fs::read_dir(world.root.0.join("data").join("files")).unwrap().count(), 0);
}

/// The largest project file there may be, and one of a year of meetings, each an hour with its transcript.
#[test]
#[ignore = "a measure, run by hand in a release build"]
fn how_long_the_others_wait_while_a_whole_project_is_shared() {
    let world = world(50_000);
    for (what, count, size) in [("as many as there may be", MEETINGS, 16_000), ("a year", 950, 18_000)] {
        let project = world.store.transaction(Time::now(), |tx| Ok(tx.create_project(&world.owner, "Made-up")?.project())).unwrap();
        let ids: Vec<Id> = (0..count).map(|_| Id::random().unwrap()).collect();
        // Each version of each meeting has bytes of its own.
        let file = |version: i64| {
            let meetings = ids.iter().map(|share_id| {
                let mut bytes = format!("{share_id} {version} ").into_bytes();
                bytes.resize(size, b'x');
                let exported_at = Time::from_millis(version);
                let facts = MeetingFacts {
                    share_id: *share_id,
                    exported_at,
                    transcript: true,
                    started_at: None,
                    ended_at: None,
                    lasted_until: None,
                };
                CheckedMeeting::new(facts, bytes)
            });
            CheckedProject::new(format!("template {version}").into_bytes(), meetings.collect())
        };
        for (how, version) in [("new", 1), ("all updated", 2), ("nothing changed", 2)] {
            let (file, stop) = (file(version), AtomicBool::new(false));
            thread::scope(|scope| {
                let reader = scope.spawn(|| {
                    let mut latencies = Vec::new();
                    for entry in world.entries.iter().cycle() {
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
                        latencies.push(read(&world, &world.people[0], *entry).0);
                    }
                    latencies.sort_unstable();
                    latencies
                });
                thread::sleep(Duration::from_millis(500));
                let asked = RefCell::new(Vec::new());
                let clock = || {
                    asked.borrow_mut().push(Instant::now());
                    Time::now()
                };
                world.store.share_project(clock, &world.owner, project, &file).unwrap();
                let (end, asked) = (Instant::now(), asked.into_inner());
                stop.store(true, Ordering::Relaxed);
                let waits = reader.join().unwrap();
                println!(
                    "{what}, {count} files of {size} bytes, {how}: {:?} in all, {:?} of it in the transaction that writes; \
                     a read meanwhile: median {:?}, longest {:?}",
                    end - asked[0],
                    end - asked[1],
                    at(&waits, 50),
                    at(&waits, 100)
                );
            });
        }
    }
}

/// What looking for the same meeting costs (#47) where a project is full: what a share waits for, then all that one
/// person has there sent again. First with no two meetings at once, as in a real project, then with files made to
/// link as many as may be, by one person who has them all, and by one of four whose meetings are linked to each
/// other's: an update mixes the groups, so that links fall and as many are made.
#[test]
#[ignore = "a measure, run by hand in a release build"]
fn how_long_it_takes_to_find_the_same_meeting_among_two_thousand() {
    const SHARES: usize = 50;
    /// The hour at which the nth meeting of a person starts, in a version of the project.
    type Hour = fn(usize, i64) -> usize;
    let cases: [(&str, usize, Hour); 4] = [
        ("none at once", 1, |n, _| n),
        ("all at once, of one person", 1, |_, _| 0),
        ("groups that change, of one person", 1, |n, version| if version == 1 { n / 100 } else { n % 100 / 5 }),
        ("groups that change, of four people", 4, |n, version| if version == 1 { n / 25 } else { (n / 25 + 1 + n % 25 % 19) % 20 }),
    ];
    let world = world(1);
    let size = || -> i64 {
        let sql = "SELECT page_count * page_size FROM pragma_page_count, pragma_page_size";
        world.store.db.lock().unwrap().query_row(sql, [], |r| r.get(0)).unwrap()
    };
    for (what, people, hour) in cases {
        let sharers: Vec<Actor> = iter::once(world.owner).chain(world.people.iter().copied()).take(people).collect();
        let made = world.store.transaction(Time::now(), |tx| {
            let project = tx.create_project(&world.owner, "Made-up")?.project();
            for who in &sharers[1..] {
                tx.authorize(&world.owner, project, Right::Manage)?.grant(who.person, Role::Contributor)?;
            }
            Ok(project)
        });
        let (project, each) = (made.unwrap(), MEETINGS / people);
        let ids: Vec<Vec<Id>> = sharers.iter().map(|_| (0..each).map(|_| Id::random().unwrap()).collect()).collect();
        let meeting = |who: usize, n: usize, version: i64| {
            let start = i64::try_from(hour(n, version)).unwrap() * 3_600_000;
            let [started_at, lasted_until] = [start, start + 3_000_000].map(|at| Some(Time::from_millis(at)));
            let (share_id, exported_at) = (ids[who][n], Time::from_millis(version));
            let facts = MeetingFacts { share_id, exported_at, transcript: false, started_at, ended_at: lasted_until, lasted_until };
            CheckedMeeting::new(facts, format!("{share_id} {version}").into_bytes())
        };
        let whole = |who: usize, version| CheckedProject::new(b"template".to_vec(), (0..each).map(|n| meeting(who, n, version)).collect());
        for (who, sharer) in sharers.iter().enumerate().skip(1) {
            world.store.share_project(Time::now, sharer, project, &whole(who, 1)).unwrap();
        }
        for (how, version) in [("new", 1), ("all updated", 2), ("nothing changed", 2)] {
            let (file, asked, before) = (whole(0, version), RefCell::new(Vec::new()), size());
            let clock = || {
                asked.borrow_mut().push(Instant::now());
                Time::now()
            };
            let events = world.store.share_project(clock, &world.owner, project, &file).unwrap().events;
            let took = asked.borrow()[1].elapsed();
            println!(
                "{what}, {each} meetings, {how}: {took:?} in the transaction that writes, {events} events, {} kB",
                (size() - before) / 1000
            );
        }
        let mut shares: Vec<Duration> = (0..SHARES)
            .map(|n| {
                let file = meeting(0, n, 3);
                let start = Instant::now();
                world.store.transaction(Time::now(), |tx| tx.authorize(&world.owner, project, Right::Contribute)?.share(&file)).unwrap();
                start.elapsed()
            })
            .collect();
        shares.sort_unstable();
        let start = Instant::now();
        let found = world.store.transaction(Time::now(), |tx| tx.authorize(&world.owner, project, Right::Read)?.same_meetings()).unwrap();
        let (sync, links) = (start.elapsed(), found.values().map(Vec::len).sum::<usize>() / 2);
        let one = an_entry(&world, project);
        let start = Instant::now();
        // Another's is as one that does not exist.
        let _ = world.store.transaction(Time::now(), |tx| tx.authorize(&world.owner, project, Right::Read)?.related(one));
        println!(
            "{what}, {links} links: a meeting updated {:?}, longest {:?}; the links of a sync {sync:?}; those of one meeting {:?}",
            at(&shares, 50),
            at(&shares, 100),
            start.elapsed()
        );
    }
}

/// An entry of this project.
fn an_entry(world: &World, project: Id) -> Id {
    world.store.transaction(Time::now(), |tx| Ok(tx.authorize(&world.owner, project, Right::Read)?.meetings()?[0].id)).unwrap()
}

/// The events of a log at the size the pages have to hold up to.
const EVENTS: usize = 1_000_000;

/// A log of [`EVENTS`] events over a year: readings by [`PEOPLE`] people of the meetings of one
/// project, and, among the very first, a handful of what the filters look for: another project,
/// its one meeting, one person. Gives back how long writing took.
fn long_log(world: &World, without_indexes: bool) -> (Duration, Actor, Id, Id) {
    if without_indexes {
        let drop = "DROP INDEX audit_event_action; DROP INDEX audit_event_project;
                    DROP INDEX audit_event_entry; DROP INDEX audit_event_actor; DROP INDEX audit_event_person;";
        world.store.db.lock().unwrap().execute_batch(drop).unwrap();
    }
    let rare = world.people[1];
    let rare_entry = Id::random().unwrap();
    let start = Instant::now();
    let rare_project = world.store.transaction(Time::now(), |tx| Ok(tx.create_project(&rare, "Comité produit")?.project())).unwrap();
    for batch in 0..EVENTS / 1000 {
        let now = Time::from_millis(1_800_000_000_000 + i64::try_from(batch).unwrap() * 31_536_000);
        world
            .store
            .transaction(now, |tx| {
                for n in 0..1000 {
                    let old = batch == 0 && n < 5;
                    let who = if old { rare } else { world.people[2 + n % (PEOPLE - 2)] };
                    let (project, entry) = if old { (rare_project, rare_entry) } else { (world.project, world.entries[n]) };
                    let action = if old { Action::MeetingShared } else { Action::FileFetched };
                    tx.record(&Record { project: Some(project), entry: Some(entry), ..Record::by(action, &who) })?;
                }
                Ok(())
            })
            .unwrap();
    }
    (start.elapsed(), rare, rare_project, rare_entry)
}

#[test]
#[ignore = "a measure, run by hand in a release build"]
fn how_long_a_page_of_a_log_of_a_million_events_takes() {
    let size = |world: &World| {
        let db = world.store.db.lock().unwrap();
        db.query_row("SELECT page_count * page_size FROM pragma_page_count, pragma_page_size", [], |r| r.get::<_, i64>(0)).unwrap()
    };
    for without_indexes in [true, false] {
        let world = world(10);
        let (wrote, ..) = long_log(&world, without_indexes);
        let which = if without_indexes { "without the five indexes" } else { "with them" };
        println!("writing {EVENTS} events {which}: {wrote:?}, database {} MB", size(&world) / 1_000_000);
    }

    let world = world(10);
    let (_, rare, rare_project, rare_entry) = long_log(&world, false);
    world.store.transaction(Time::now(), |tx| Ok(tx.db.execute("UPDATE person SET server_role = 'admin'", [])?)).unwrap();
    let admin = world.owner;
    // The first hours of the year of the log.
    let old = Period { from: Time::from_millis(1_800_000_000_000), until: Time::from_millis(1_800_000_100_000) };
    let kind = |kind| Wanted { kind: Some(kind), ..Wanted::default() };
    let pages: [(&str, Option<Id>, Option<Id>, Wanted); 11] = [
        ("everything", None, None, Wanted::default()),
        ("a kind that is most of the log", None, None, kind(Kind::Reading)),
        ("a rare kind", None, None, kind(Kind::Sharing)),
        ("a kind of which there is nothing", None, None, kind(Kind::Administration)),
        ("an old period", None, None, Wanted { period: old, ..Wanted::default() }),
        ("an old period and a kind", None, None, Wanted { period: old, ..kind(Kind::Sharing) }),
        ("the large project", Some(world.project), None, Wanted::default()),
        ("a rare project", Some(rare_project), None, Wanted::default()),
        ("the large project, a rare kind", Some(world.project), None, kind(Kind::Projects)),
        ("a meeting that is read a lot", None, Some(world.entries[0]), Wanted::default()),
        ("a rare meeting", None, Some(rare_entry), Wanted::default()),
    ];
    let time = |label: &str, page: &dyn Fn(&Tx<'_>) -> Result<Log, Error>| {
        let mut taken: Vec<(Duration, usize)> = (0..20)
            .map(|_| {
                let start = Instant::now();
                let found = world.store.transaction(Time::now(), |tx| Ok(page(tx)?.events.len())).unwrap();
                (start.elapsed(), found)
            })
            .collect();
        taken.sort_unstable();
        println!("{label}: {} events, median {:?}, longest {:?}", taken[0].1, taken[10].0, taken[19].0);
    };
    for (label, project, meeting, wanted) in pages {
        time(label, &|tx| tx.administrator(&admin)?.log(project, meeting, &wanted));
    }
    time("a rare person, their request written", &|tx| tx.administrator(&admin)?.look_up(rare.person, &Wanted::default()));
    let busy = world.people[2].person;
    time("a person who read much, their request written", &|tx| tx.administrator(&admin)?.look_up(busy, &Wanted::default()));
    time("a person, a kind they have little of", &|tx| tx.administrator(&admin)?.look_up(busy, &kind(Kind::SignIns)));

    // Verifying and downloading it, while a meeting is read over and over.
    for what in ["verifying", "downloading"] {
        let stop = AtomicBool::new(false);
        let (took, latencies) = thread::scope(|scope| {
            let reader = scope.spawn(|| {
                let mut latencies = Vec::new();
                while !stop.load(Ordering::Relaxed) {
                    latencies.push(read(&world, &world.people[0], world.entries[0]).0);
                }
                latencies.sort_unstable();
                latencies
            });
            let start = Instant::now();
            if what == "verifying" {
                assert!(matches!(world.store.verify_audit().unwrap(), Verification::Intact { .. }));
            } else {
                let export = |tx: &Tx<'_>| tx.administrator(&admin)?.export(Period::default());
                let mut export = world.store.transaction(Time::now(), export).unwrap();
                while world.store.export_piece(&mut export).unwrap().is_some() {}
            }
            let took = start.elapsed();
            stop.store(true, Ordering::Relaxed);
            (took, reader.join().unwrap())
        });
        let (median, p99, longest) = (at(&latencies, 50), at(&latencies, 99), at(&latencies, 100));
        println!("{what}: {took:?}, {} reads meanwhile: median {median:?}, p99 {p99:?}, longest {longest:?}", latencies.len());
    }
}

/// « Ma trace » (#117) of somebody who did 50,000 of the [`EVENTS`] and about whom 1,000 others
/// are, and of the one who shared every meeting.
#[test]
#[ignore = "a measure, run by hand in a release build"]
fn how_long_ones_own_part_of_a_log_of_a_million_events_takes() {
    let world = world(10);
    let (busy, quiet) = (world.people[1], world.people[0]);
    for batch in 0..EVENTS / 1000 {
        let now = Time::from_millis(1_800_000_000_000 + i64::try_from(batch).unwrap() * 31_536_000);
        world
            .store
            .transaction(now, |tx| {
                for n in 0..999 {
                    let who = if n % 20 == 0 { busy } else { world.people[2 + n % (PEOPLE - 2)] };
                    let record = Record::by(Action::FileFetched, &who);
                    tx.record(&Record { project: Some(world.project), entry: Some(world.entries[n]), ..record })?;
                }
                let record = Record::by(Action::RoleChanged, &world.owner);
                tx.record(&Record { project: Some(world.project), person: Some(busy.person), ..record })
            })
            .unwrap();
    }
    let time = |label: &str, work: &dyn Fn(&Tx<'_>) -> Result<usize, Error>| {
        let mut taken: Vec<(Duration, usize)> = (0..20)
            .map(|_| {
                let start = Instant::now();
                let found = world.store.transaction(Time::now(), work).unwrap();
                (start.elapsed(), found)
            })
            .collect();
        taken.sort_unstable();
        println!("{label}: {} rows, median {:?}, longest {:?}", taken[0].1, taken[10].0, taken[19].0);
    };
    let old = Cursor { at: Time::from_millis(1_800_000_100_000), seq: i64::MAX };
    time("my log, the first page", &|tx| Ok(tx.own_log(&busy, None)?.events.len()));
    time("my log, a page a year back", &|tx| Ok(tx.own_log(&busy, Some(old))?.events.len()));
    time("my log, somebody who did nothing", &|tx| Ok(tx.own_log(&quiet, None)?.events.len()));
    time("what I shared, a page of 2,000 meetings", &|tx| Ok(tx.shared_by_me(&world.owner, None)?.meetings.len()));
    time("who received a meeting read a lot", &|tx| Ok(tx.shared_log(&world.owner, world.entries[0], None)?.events.len()));

    let stop = AtomicBool::new(false);
    let (took, events, latencies) = thread::scope(|scope| {
        let reader = scope.spawn(|| {
            let mut latencies = Vec::new();
            while !stop.load(Ordering::Relaxed) {
                latencies.push(read(&world, &world.people[0], world.entries[0]).0);
            }
            latencies.sort_unstable();
            latencies
        });
        let start = Instant::now();
        let mut export = world.store.transaction(Time::now(), |tx| tx.own_export(&busy)).unwrap();
        let mut events = 0;
        while let Some(piece) = world.store.own_piece(Time::now(), &mut export).unwrap() {
            events += piece.len();
        }
        let took = start.elapsed();
        stop.store(true, Ordering::Relaxed);
        (took, events, reader.join().unwrap())
    });
    let (median, p99, longest) = (at(&latencies, 50), at(&latencies, 99), at(&latencies, 100));
    println!(
        "my download: {events} events in {took:?}, {} reads meanwhile: median {median:?}, p99 {p99:?}, longest {longest:?}",
        latencies.len()
    );
}

/// A group of 5,000 people, all subscribed, is given a role in a project, then loses it; and one
/// person's sign-in changes their place in it.
#[test]
#[ignore = "a measure, run by hand in a release build"]
fn how_long_a_group_of_five_thousand_takes() {
    let world = world(100);
    let admin = world.owner;
    let operator = Operator::open(&world.root.0.join("data")).unwrap();
    operator.bootstrap_administrator(Time::now(), admin.person).unwrap();
    let group = world.store.transaction(Time::now(), |tx| tx.administrator(&admin)?.add_group("orbis-everyone", "Everyone")).unwrap();
    world
        .store
        .transaction(Time::now(), |tx| {
            for n in 0..5000 {
                let person = Id::random()?;
                tx.db.execute(
                    "INSERT INTO person (id, issuer, subject, name) VALUES (?1, 'https://id.orbis.example', ?2, ?2)",
                    rusqlite::params![person, format!("member-{n}")],
                )?;
                tx.db.execute("INSERT INTO group_member (person_id, group_id) VALUES (?1, ?2)", [person, group])?;
            }
            Ok(())
        })
        .unwrap();
    let timed = |what: &str, work: &dyn Fn(&Tx<'_>) -> Result<(), Error>| {
        let start = Instant::now();
        world.store.transaction(Time::now(), work).unwrap();
        println!("{what}: {:?}", start.elapsed());
    };
    timed("the group is given a role", &|tx| tx.authorize(&admin, world.project, Right::Manage)?.grant_group(group, Role::Reader));
    timed("they all subscribe", &|tx| {
        tx.db.execute(
            "INSERT OR IGNORE INTO subscription (person_id, project_id) SELECT person_id, ?1 FROM group_member",
            [world.project],
        )?;
        Ok(())
    });
    timed("one authorization", &|tx| tx.authorize(&world.people[0], world.project, Right::Read).map(drop));
    timed("the members are listed", &|tx| tx.authorize(&admin, world.project, Right::Manage)?.members().map(drop));
    timed("the administration lists people", &|tx| tx.administrator(&admin)?.people().map(drop));
    timed("the administration lists projects", &|tx| tx.administrator(&admin)?.projects().map(drop));
    timed("the role is taken away", &|tx| tx.authorize(&admin, world.project, Right::Manage)?.remove_group_role(group));
}

/// « Personnes » for 5,000 people with 3 computers each, 50 groups of which each is in 3, and a year
/// of weekly sign-ins in the log (260,000 events).
#[test]
#[ignore = "a measure, run by hand in a release build"]
fn how_long_the_administration_takes_to_list_five_thousand_people() {
    let world = world(100);
    let admin = world.owner;
    let operator = Operator::open(&world.root.0.join("data")).unwrap();
    operator.bootstrap_administrator(Time::now(), admin.person).unwrap();
    let groups: Vec<Id> = (0..50)
        .map(|n| {
            let add = |tx: &Tx<'_>| tx.administrator(&admin)?.add_group(&format!("orbis-{n}"), &format!("Team {n:02}"));
            world.store.transaction(Time::now(), add).unwrap()
        })
        .collect();
    let now = Time::now();
    world
        .store
        .transaction(now, |tx| {
            let people = (0..5000)
                .map(|n| {
                    let person = Id::random()?;
                    tx.db.execute(
                        "INSERT INTO person (id, issuer, subject, name) VALUES (?1, 'https://id.orbis.example', ?2, ?2)",
                        rusqlite::params![person, format!("member-{n}")],
                    )?;
                    for g in 0..3 {
                        tx.db.execute("INSERT INTO group_member (person_id, group_id) VALUES (?1, ?2)", [person, groups[(n + g) % 50]])?;
                    }
                    let mut computers = Vec::new();
                    for _ in 0..3 {
                        let device = Id::random()?;
                        tx.db.execute(
                            "INSERT INTO device (id, person_id, name, created_at, last_seen_at, word_at, asked_at)
                             VALUES (?1, ?2, 'Khairan', ?3, ?3, ?3, ?3)",
                            rusqlite::params![device, person, now],
                        )?;
                        tx.db.execute(
                            "INSERT INTO token (device_id, kind, hash, expires_at) VALUES (?1, 'refresh', randomblob(32), ?2)",
                            rusqlite::params![device, now.plus(Duration::from_secs(3600))],
                        )?;
                        computers.push(device);
                    }
                    Ok((person, computers[0]))
                })
                .collect::<Result<Vec<_>, Error>>()?;
            tx.change(|| {
                for _week in 0..52 {
                    for &(person, device) in &people {
                        tx.record(&Record::by(Action::SignedIn, &Actor::app(person, device)))?;
                    }
                }
                Ok(())
            })
        })
        .unwrap();
    let mut taken: Vec<Duration> = (0..21)
        .map(|_| {
            let start = Instant::now();
            world.store.transaction(Time::now(), |tx| tx.administrator(&admin)?.people().map(drop)).unwrap();
            start.elapsed()
        })
        .collect();
    taken.sort_unstable();
    println!("people: median {:?}, slowest {:?}", at(&taken, 50), taken[taken.len() - 1]);
}

/// Makes, in `KHAIRAN_COMPANY`, a year of a made-up company of `KHAIRAN_PEOPLE` people, for
/// `crates/khairan-server/tests/sizing.rs` to serve: teams of 10, a project each, 200 meetings shared
/// by each person, and each meeting received by the 10 of its team. The files are a few bytes: what
/// they weigh is counted apart.
#[test]
#[ignore = "a measure, run by hand in a release build"]
fn a_year_of_a_company_to_measure_the_server_on() {
    const TEAM: usize = 10;
    let Some(root) = std::env::var_os("KHAIRAN_COMPANY").map(PathBuf::from) else { return };
    let people: usize = std::env::var("KHAIRAN_PEOPLE").expect("KHAIRAN_PEOPLE").parse().unwrap();
    fs::create_dir_all(&root).unwrap();
    let store = Store::open(&root.join("data")).unwrap();
    let sign_in = |n: usize| {
        let subject = format!("person-{n}");
        let who = SignIn {
            issuer: "https://login.orbis.example",
            subject: &subject,
            name: &subject,
            email: None,
            device_name: "Khairan",
            administrator_by_group: None,
            project_creator: false,
            groups: &[],
        };
        store.sign_in(Time::now(), &who, Duration::from_secs(7 * 24 * 3600)).unwrap().1
    };
    let started = Instant::now();
    let members: Vec<Actor> = (0..people).map(|n| store.authenticate(Time::now(), &sign_in(n).access_token).unwrap()).collect();
    let mut read = Vec::new();
    for (number, team) in members.chunks(TEAM).enumerate() {
        let entries: Vec<(Id, FileHash)> = (0..team.len() * 200)
            .map(|n| {
                let bytes = format!("made-up minutes {number} {n}").into_bytes();
                let hash = FileHash::of(&bytes);
                fs::write(root.join("data").join("files").join(hash.to_string()), bytes).unwrap();
                (Id::random().unwrap(), hash)
            })
            .collect();
        let project = store
            .transaction(Time::now(), |tx| {
                let project = tx.create_project(&team[0], &format!("Made-up team {number}"))?.project();
                for member in &team[1..] {
                    tx.authorize(&team[0], project, Right::Manage)?.grant(member.person, Role::Contributor)?;
                }
                for member in team {
                    tx.authorize(member, project, Right::Read)?.subscribe()?;
                }
                for (id, hash) in &entries {
                    tx.db.execute(
                        "INSERT INTO shared_meeting (id, share_id, shared_by, project_id, file_hash, exported_at, uploaded_at, transcript, size)
                         VALUES (?1, ?1, ?2, ?3, ?4, 0, 0, 0, 0)",
                        rusqlite::params![id, team[0].person, project, hash],
                    )?;
                }
                Ok(project)
            })
            .unwrap();
        for part in entries.chunks(200) {
            store
                .transaction(Time::now(), |tx| {
                    for (entry, _) in part {
                        for member in team {
                            let record = Record { project: Some(project), entry: Some(*entry), ..Record::by(Action::FileFetched, member) };
                            tx.record(&record)?;
                        }
                    }
                    Ok(())
                })
                .unwrap();
        }
        read.push(entries.iter().take(20).map(|(id, _)| id.to_string()).collect::<Vec<_>>().join(" "));
    }
    // Access tokens last 15 minutes: they are made last.
    let tokens: String = (0..people).map(|n| format!("{} {}\n", sign_in(n).access_token, read[n / TEAM])).collect();
    fs::write(root.join("tokens"), tokens).unwrap();
    println!("a year of {people} people written in {:?}", started.elapsed());
}

/// Everything exported: 100,000 meetings of 100 kB, in 100 projects. It writes 20 GB.
#[test]
#[ignore = "a measure, run by hand in a release build"]
fn how_long_an_export_of_a_hundred_thousand_meetings_takes() {
    let world = world(100);
    let data = world.root.0.join("data");
    world
        .store
        .transaction(Time::now(), |tx| {
            let mut project = world.project;
            for n in 0..100_000 - MEETINGS {
                if n % 1_000 == 0 {
                    project = tx.create_project(&world.owner, "Made-up")?.project();
                }
                let mut bytes = format!("made-up minutes, exported {n} ").into_bytes();
                bytes.resize(100_000, b'x');
                let hash = FileHash::of(&bytes);
                fs::write(data.join("files").join(hash.to_string()), bytes)?;
                let id = Id::random()?;
                tx.db.execute(
                    "INSERT INTO shared_meeting (id, share_id, shared_by, project_id, file_hash, exported_at, uploaded_at, transcript, size)
                     VALUES (?1, ?1, ?2, ?3, ?4, 0, 0, 0, 0)",
                    rusqlite::params![id, world.owner.person, project, hash],
                )?;
            }
            Ok(())
        })
        .unwrap();
    // The first 2,000 are the small ones of `world`: made as large as the others.
    world
        .store
        .transaction(Time::now(), |tx| {
            for (n, entry) in world.entries.iter().enumerate() {
                let mut bytes = format!("made-up minutes, grown {n} ").into_bytes();
                bytes.resize(100_000, b'x');
                let hash = FileHash::of(&bytes);
                fs::write(data.join("files").join(hash.to_string()), bytes)?;
                tx.db.execute("UPDATE shared_meeting SET file_hash = ?2 WHERE id = ?1", rusqlite::params![entry, hash])?;
            }
            Ok(())
        })
        .unwrap();
    let server = ServedBy { name: "Orbis", version: "measure" };
    let start = Instant::now();
    let done = Operator::open(&data).unwrap().export_all(Time::now(), &server, &world.root.0.join("export")).unwrap();
    println!("{} meetings of {} projects exported in {:?}", done.meetings, done.projects, start.elapsed());
}

/// Somebody who shared 10,000 meetings, in five projects, has them withdrawn while others receive
/// files: what one of them waits for.
#[test]
#[ignore = "a measure, run by hand in a release build"]
fn how_long_the_others_wait_while_ten_thousand_meetings_are_withdrawn() {
    let world = world(1_000);
    let data = world.root.0.join("data");
    let leaver = world.people[0].person;
    world
        .store
        .transaction(Time::now(), |tx| {
            let mut project = world.project;
            for n in 0..10_000 {
                if n % MEETINGS == 0 {
                    project = tx.create_project(&world.owner, "Made-up")?.project();
                }
                let bytes = format!("made-up minutes, withdrawn {n}").into_bytes();
                let hash = FileHash::of(&bytes);
                fs::write(data.join("files").join(hash.to_string()), bytes)?;
                let id = Id::random()?;
                tx.db.execute(
                    "INSERT INTO shared_meeting (id, share_id, shared_by, project_id, file_hash, exported_at, uploaded_at, transcript, size)
                     VALUES (?1, ?1, ?2, ?3, ?4, 0, 0, 0, 0)",
                    rusqlite::params![id, leaver, project, hash],
                )?;
            }
            tx.db.execute("UPDATE person SET server_role = 'admin' WHERE id = ?1", [world.owner.person])?;
            tx.db.execute("UPDATE person SET closed_at = 0 WHERE id = ?1", [leaver])?;
            Ok(())
        })
        .unwrap();
    let stop = AtomicBool::new(false);
    let (alone, beside, took, withdrawn) = thread::scope(|scope| {
        let readers: Vec<_> = world.people[1..6]
            .iter()
            .map(|who| {
                let (world, stop) = (&world, &stop);
                scope.spawn(move || {
                    let mut waits = Vec::new();
                    while !stop.load(Ordering::Relaxed) {
                        let asked = Instant::now();
                        waits.push((asked, read(world, who, world.entries[waits.len() % MEETINGS]).1));
                    }
                    waits
                })
            })
            .collect();
        // Alone first, for what the machine makes anybody wait without a withdrawal.
        thread::sleep(Duration::from_secs(10));
        let start = Instant::now();
        let withdrawn = world.store.withdraw_shared(Time::now(), &world.owner, leaver).unwrap();
        let took = start.elapsed();
        stop.store(true, Ordering::Relaxed);
        let (mut alone, mut beside) = (Vec::new(), Vec::new());
        for (asked, waited) in readers.into_iter().flat_map(|r| r.join().unwrap()) {
            if asked < start { alone.push(waited) } else { beside.push(waited) }
        }
        alone.sort_unstable();
        beside.sort_unstable();
        (alone, beside, took, withdrawn)
    });
    println!("{withdrawn} meetings withdrawn in {took:?}");
    for (when, waits) in [("alone", alone), ("beside the withdrawal", beside)] {
        println!(
            "{} reads {when}, waiting: median {:?}, 99th {:?}, longest {:?}",
            waits.len(),
            at(&waits, 50),
            at(&waits, 99),
            at(&waits, 100)
        );
    }
}

/// A share where the three limits are set, on a server of nearly 100,000 meetings in 50 projects,
/// by somebody who has 10,000 of them: each share adds up its project, its sharer and the whole
/// server while it holds the connection.
#[test]
#[ignore = "a measure, run by hand in a release build"]
fn how_long_a_share_takes_under_the_three_limits() {
    const PROJECTS: usize = 50;
    const SHARED: usize = 100;
    let World { root: _root, mut store, owner, project, .. } = world(1);
    let other = {
        let who = SignIn {
            issuer: "https://id.orbis.example",
            subject: "other",
            name: "other",
            email: None,
            device_name: "Khairan",
            administrator_by_group: None,
            project_creator: false,
            groups: &[],
        };
        let (_, tokens) = store.sign_in(Time::now(), &who, Duration::from_secs(3600)).unwrap();
        store.authenticate(Time::now(), &tokens.access_token).unwrap().person
    };
    let mine = store
        .transaction(Time::now(), |tx| {
            let mut all = vec![project];
            for n in 1..PROJECTS {
                all.push(tx.create_project(&owner, &format!("Made-up {n}"))?.project());
            }
            let mine = all[PROJECTS - 1];
            // The first has its meetings already; the last keeps room for what is measured.
            let insert =
                "INSERT INTO shared_meeting (id, share_id, shared_by, project_id, file_hash, exported_at, uploaded_at, transcript, size)
                          VALUES (?1, ?1, ?2, ?3, ?4, 0, 0, 0, 50000)";
            let mut insert = tx.db.prepare(insert)?;
            let mut theirs = 10_000 - MEETINGS;
            for (number, &into) in all.iter().enumerate().skip(1) {
                let meetings = if number == PROJECTS - 1 { MEETINGS - SHARED } else { MEETINGS };
                for _ in 0..meetings {
                    let id = Id::random()?;
                    let sharer = if theirs > 0 { owner.person } else { other };
                    theirs = theirs.saturating_sub(1);
                    insert.execute(rusqlite::params![id, sharer, into, FileHash::of(id.to_string().as_bytes())])?;
                }
            }
            Ok(mine)
        })
        .unwrap();
    let count = |sql: &str| store.read(|db| Ok(db.query_row(sql, [owner.person], |r| r.get::<_, i64>(0))?)).unwrap();
    let all = count("SELECT count(*) FROM shared_meeting WHERE ?1 IS NOT NULL");
    let own = count("SELECT count(*) FROM shared_meeting WHERE shared_by = ?1");

    let none = StorageLimits::default();
    let far = Some(u64::MAX / 2);
    let each = StorageLimits { project: far, person: far, server: far };
    let mut took = [Vec::new(), Vec::new()];
    // Turn about, so that whatever else the machine does weighs on both alike.
    for n in 0..SHARED {
        let set = n % 2;
        store.limit_storage([none, each][set]);
        let facts = MeetingFacts {
            share_id: Id::random().unwrap(),
            exported_at: Time::now(),
            transcript: false,
            started_at: None,
            ended_at: None,
            lasted_until: None,
        };
        let file = CheckedMeeting::for_tests(facts, format!("shared under limits {n}").into_bytes());
        let started = Instant::now();
        store.transaction(Time::now(), |tx| tx.authorize(&owner, mine, Right::Contribute)?.share(&file)).unwrap();
        took[set].push(started.elapsed());
    }
    let mut sums = Vec::new();
    for _ in 0..50 {
        let started = Instant::now();
        store.stored_bytes().unwrap();
        sums.push(started.elapsed());
    }
    let [mut without, mut with] = took;
    for sorted in [&mut without, &mut with, &mut sums] {
        sorted.sort_unstable();
    }
    println!("{all} meetings in {PROJECTS} projects, {own} of them by who shares");
    println!("a share, no limit set: median {:?}, 90th {:?}", at(&without, 50), at(&without, 90));
    println!("a share, three limits: median {:?}, 90th {:?}", at(&with, 50), at(&with, 90));
    println!("adding up the whole server alone: median {:?}, 90th {:?}", at(&sums, 50), at(&sums, 90));
}

/// What a year of one backup an hour leaves in the database: the events, their indexes and nothing
/// else.
#[test]
#[ignore = "a measure, run by hand in a release build"]
fn how_much_a_year_of_hourly_backups_adds() {
    let world = world(1_000);
    let data = world.root.0.join("data");
    let size = || {
        assert!(world.store.truncate_log().unwrap());
        fs::metadata(data.join("server.db")).unwrap().len()
    };
    let before = size();
    let mut db = db::connect(&data.join("server.db")).unwrap();
    db::harden(&db).unwrap();
    let now = Time::now();
    for hour in 0..24 * 365 {
        let at = Time::from_millis(now.millis() + hour * 3_600_000);
        audit::append_alone(&mut db, at, Action::BackupMade).unwrap();
    }
    drop(db);
    let added = size() - before;
    println!("8,760 backups add {added} bytes, {} an event", added / 8_760);
}
