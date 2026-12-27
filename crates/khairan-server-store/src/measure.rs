//! Measures to run by hand, in a release build, on the kind of machine that matters:
//!
//! ```text
//! cargo test --release -p khairan-server-store measure -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Their figures are in docs/design.md, section 4.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use super::*;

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
                    "INSERT INTO shared_meeting (id, share_id, shared_by, project_id, file_hash, exported_at, uploaded_at, transcript)
                     VALUES (?1, ?1, ?2, ?3, ?4, 0, 0, 0)",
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
