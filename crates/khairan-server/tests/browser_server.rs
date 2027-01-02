//! **Not a test**: the server that the browser tests of `web/` drive, and never a part of what is
//! installed. It is the real service (router, sign-in, store) with the made-up identity provider,
//! a made-up world of Orbis, and one change: the provider's name is resolved to this computer. It
//! is served over `https`, as behind an installation's reverse proxy: WebKit keeps no `Secure` cookie
//! of an `http` page, the loopback address included.
//!
//! It prints `SERVER <address>` and serves until its input closes. A browser chooses who signs in
//! with a cookie `person=<key>` on the provider's host (see [`PEOPLE`]).
#![cfg(test)]

mod common;
#[path = "common/provider.rs"]
#[allow(dead_code, reason = "each test binary uses a part of the fake provider")]
mod provider;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::Folder;
use khairan_server::api::app;
use khairan_server::config::load;
use khairan_server::data::Data;
use khairan_server::http::{Info, Limits, Log, serve};
use khairan_server::oauth::{self, Clock};
use khairan_server::sign_in::{Provider, outbound};
use khairan_server::team_settings;
use khairan_server_outbound::Resolve;
use khairan_server_store::{Actor, CheckedMeeting, Id, MeetingFacts, Right, Role, SignIn, Store, Time};
use provider::{CLIENT_ID, Key, SECRET};
use serde_json::json;
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

/// The key of the cookie, the name and the address. `lea` administers.
const PEOPLE: [(&str, &str, &str); 7] = [
    ("lea", "Léa Martin", "lea.martin@orbis.example"),
    ("bruno", "Bruno Petit", "bruno.petit@orbis.example"),
    ("chloe", "Chloé Nguyen", "chloe.nguyen@orbis.example"),
    ("hugo", "Hugo Bernard", "hugo.bernard@orbis.example"),
    // A name may be anything, and an address may be missing.
    ("markup", "<img src=x onerror=alert(1)> WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW שלום עולם", ""),
    ("emma", "Emma Leroy", "emma.leroy@orbis.example"),
    // Has not signed in yet: the seed leaves them out.
    ("nadia", "Nadia Haddad", "nadia.haddad@orbis.example"),
];

struct Seed<'a> {
    store: &'a Store,
    issuer: &'a str,
}

impl Seed<'_> {
    fn person(&self, key: &str, name: &str, email: &str) -> (Id, Actor) {
        self.person_in(key, name, email, &[])
    }

    /// Somebody the directory says is in `groups`.
    fn person_in(&self, key: &str, name: &str, email: &str, groups: &[String]) -> (Id, Actor) {
        let who = SignIn {
            issuer: self.issuer,
            subject: key,
            name,
            email: Some(email).filter(|email| !email.is_empty()),
            device_name: "",
            administrator_by_group: Some(key == "lea"),
            project_creator: false,
            groups,
        };
        let opened = self.store.open_session(Time::now(), &who).unwrap();
        let actor = self.store.session(Time::now(), &opened.token).unwrap();
        // They have been here before: only who the seed leaves out is shown the notice.
        self.store.transaction(Time::now(), |tx| tx.read_notice(&actor)).unwrap();
        (opened.person, actor)
    }

    fn project(&self, owner: &Actor, name: &str, members: &[(Id, Role)], meetings: usize) -> Id {
        let project = self.store.transaction(Time::now(), |tx| Ok(tx.create_project(owner, name)?.project())).unwrap();
        for &(person, role) in members {
            let grant = self.store.transaction(Time::now(), |tx| tx.authorize(owner, project, Right::Manage)?.grant(person, role));
            grant.unwrap();
        }
        for n in 0..meetings {
            // One entry for a person and a share id: each meeting needs its own.
            static SHARED: AtomicUsize = AtomicUsize::new(0);
            let shared = SHARED.fetch_add(1, Ordering::Relaxed);
            let facts = MeetingFacts {
                share_id: Id::parse(&format!("00000000-0000-4000-8000-{shared:012}")).unwrap(),
                exported_at: Time::now(),
                transcript: false,
                started_at: None,
                ended_at: None,
                lasted_until: None,
            };
            let file = CheckedMeeting::for_tests(facts, format!("made-up meeting {n} of {name}").into_bytes());
            let share = |tx: &khairan_server_store::Tx<'_>| tx.authorize(owner, project, Right::Contribute)?.share(&file);
            self.store.transaction(Time::now(), share).unwrap();
        }
        project
    }
}

fn orbis(seed: &Seed<'_>) {
    let people: HashMap<&str, (Id, Actor)> =
        PEOPLE.iter().filter(|(key, ..)| *key != "nadia").map(|(key, name, email)| (*key, seed.person(key, name, email))).collect();
    let id = |key: &str| people[key].0;
    let actor = |key: &str| &people[key].1;
    use Role::{Contributor, Owner, Reader};

    let site = seed.project(actor("lea"), "Refonte du site", &[(id("bruno"), Contributor), (id("chloe"), Reader)], 3);
    seed.project(actor("bruno"), "Comité produit", &[(id("lea"), Contributor), (id("hugo"), Owner)], 1);
    let moving = seed.project(actor("lea"), "Déménagement des bureaux", &[(id("hugo"), Reader)], 2);
    seed.store.transaction(Time::now(), |tx| tx.authorize(actor("lea"), moving, Right::Manage)?.archive()).unwrap();
    seed.project(actor("chloe"), "Recrutement 2027", &[(id("markup"), Contributor)], 0);
    seed.project(actor("emma"), "Ancien partenariat", &[(id("bruno"), Reader)], 1);
    seed.store.transaction(Time::now(), |tx| tx.administrator(actor("lea"))?.close_account(id("emma"))).unwrap();
    // A history worth reading.
    let change = |role| seed.store.transaction(Time::now(), |tx| tx.authorize(actor("lea"), site, Right::Manage)?.grant(id("chloe"), role));
    change(Contributor).unwrap();
    change(Reader).unwrap();

    // Meetings received, for the log to say who read what.
    let meetings = seed.store.transaction(Time::now(), |tx| tx.authorize(actor("lea"), site, Right::Read)?.meetings()).unwrap();
    for (who, meeting) in [("chloe", 0), ("bruno", 0), ("chloe", 1)] {
        seed.store.read_meeting_file(Time::now(), actor(who), meetings[meeting].id).unwrap();
    }

    // What an account page lists: another browser and an application.
    seed.person("lea", "Léa Martin", "lea.martin@orbis.example");
    let app = SignIn {
        issuer: seed.issuer,
        subject: "lea",
        name: "Léa Martin",
        email: Some("lea.martin@orbis.example"),
        device_name: "Khairan (macOS)",
        administrator_by_group: Some(true),
        project_creator: false,
        groups: &[],
    };
    seed.store.sign_in(Time::now(), &app, Duration::from_secs(7 * 24 * 3600)).unwrap();
}

/// The world of Orbis under the three storage limits, with one meeting that weighs something.
fn limits(seed: &Seed<'_>) {
    orbis(seed);
    let (_, lea) = seed.person("lea", "Léa Martin", "lea.martin@orbis.example");
    let facts = MeetingFacts {
        share_id: Id::parse("00000000-0000-4000-8000-999999999999").unwrap(),
        exported_at: Time::now(),
        transcript: false,
        started_at: None,
        ended_at: None,
        lasted_until: None,
    };
    let file = CheckedMeeting::for_tests(facts, vec![b'm'; 5 * 1024 * 1024]);
    let share = |tx: &khairan_server_store::Tx<'_>| {
        let mine = tx.my_access(&lea)?.projects;
        let site = mine.iter().find(|p| p.name == "Refonte du site").unwrap().project;
        tx.authorize(&lea, site, Right::Contribute)?.share(&file)
    };
    seed.store.transaction(Time::now(), share).unwrap();
}

/// One meeting that three people recorded: Léa's and Bruno's are linked by their times, Hugo sent the file of Léa,
/// and another of Bruno's only overlaps them.
fn same(seed: &Seed<'_>) {
    let person = |key: &str| {
        let (key, name, email) = PEOPLE.iter().find(|(known, ..)| *known == key).unwrap();
        seed.person(key, name, email)
    };
    let [lea, bruno, hugo, chloe] = ["lea", "bruno", "hugo", "chloe"].map(person);
    let members = [(bruno.0, Role::Contributor), (hugo.0, Role::Contributor), (chloe.0, Role::Reader)];
    let project = seed.project(&lea.1, "Refonte du site", &members, 0);
    let nine = Time::from_rfc3339("2027-01-04T09:00:00Z").unwrap();
    for (share, who, from, until) in [(1, &lea, 0, 60), (2, &bruno, 5, 65), (1, &hugo, 0, 60), (3, &bruno, 45, 105)] {
        let [from, until] = [from, until].map(|minutes| Some(nine.plus(Duration::from_secs(minutes * 60))));
        let facts = MeetingFacts {
            share_id: Id::parse(&format!("00000000-0000-4000-8000-{share:012}")).unwrap(),
            exported_at: nine,
            transcript: false,
            started_at: from,
            ended_at: until,
            lasted_until: until,
        };
        let file = CheckedMeeting::for_tests(facts, format!("made-up meeting {share}").into_bytes());
        seed.store.transaction(Time::now(), |tx| tx.authorize(&who.1, project, Right::Contribute)?.share(&file)).unwrap();
    }
}

/// What the lists have to hold up to: 2,000 people, 500 projects, all of which `lea` owns.
fn large(seed: &Seed<'_>) {
    let (_, lea) = seed.person("lea", "Léa Martin", "lea.martin@orbis.example");
    for n in 0..1_999 {
        seed.person(&format!("p{n}"), &format!("Personne {n:04}"), &format!("personne.{n}@orbis.example"));
    }
    for n in 0..500 {
        seed.project(&lea, &format!("Projet {n:03}"), &[], 0);
    }
}

/// Groups that give roles: a project whose members are too many to draw at once, and one that
/// Hugo owns through a group alone.
fn crowd(seed: &Seed<'_>) {
    let (_, lea) = seed.person("lea", "Léa Martin", "lea.martin@orbis.example");
    let group = |value: &str, name: &str| seed.store.transaction(Time::now(), |tx| tx.administrator(&lea)?.add_group(value, name)).unwrap();
    let everyone = group("orbis-all", "Tout Orbis");
    let design = group("orbis-design", "Équipe design");
    for n in 0..150 {
        let in_all = ["orbis-all".to_owned()];
        seed.person_in(&format!("p{n}"), &format!("Personne {n:04}"), &format!("personne.{n}@orbis.example"), &in_all);
    }
    seed.person_in("hugo", "Hugo Bernard", "hugo.bernard@orbis.example", &["orbis-design".to_owned()]);
    for (name, group, role) in [("Grand projet", everyone, Role::Reader), ("Budget", design, Role::Owner)] {
        let project = seed.project(&lea, name, &[], 0);
        seed.store.transaction(Time::now(), |tx| tx.authorize(&lea, project, Right::Manage)?.grant_group(group, role)).unwrap();
    }
}

#[tokio::test]
#[ignore = "not a test: the server that the browser tests of web/ drive, until its input closes"]
async fn serve_for_browsers() {
    // Without a world to make, nobody is waiting for it: `cargo test -- --ignored` goes on.
    let Ok(seed_name) = std::env::var("SEED") else { return };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let fake = provider::start(Key::ec("first")).await;
    // Today's identity tokens, not those of the Rust tests' frozen clock.
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    fake.behave(|b| {
        b.claim_changes = json!({ "iat": now, "exp": now + 3600 });
        b.people = PEOPLE
            .iter()
            .map(|(key, name, email)| {
                let groups = match *key {
                    "lea" => vec!["khairan-admins"],
                    // A group nobody chose until a test does.
                    "hugo" => vec!["orbis-design"],
                    _ => vec![],
                };
                let mut claims = json!({ "sub": key, "name": name, "email": email, "email_verified": true, "groups": groups });
                if email.is_empty() {
                    claims.as_object_mut().unwrap().remove("email");
                }
                ((*key).to_owned(), claims)
            })
            .collect();
    });

    let folder = Folder::new();
    let data = folder.dir("data", 0o700);
    let authority = folder.file("authority.pem", &fake.authority_pem, 0o644);
    // Team settings in one world only: the others say that there are none.
    let policy = (seed_name == "orbis").then(|| {
        let settings = "# The operator's note\n[team]\nname = \"Orbis\"\n\n[[vocabulary]]\nterm = \"Tamarin\"\n\n\
                        [privacy]\naudio_retention_days = 30\n";
        format!("[policy]\nteam_settings_file = \"{}\"\n", folder.file("team-settings.toml", settings, 0o600).display())
    });
    let storage =
        (seed_name == "limits").then(|| "[policy]\nmax_project_mb = 2048\nmax_person_mb = 1024\nmax_server_mb = 102400\n".to_owned());
    let policy = policy.or(storage).unwrap_or_default();
    let text = format!(
        "data_dir = \"{}\"\npublic_url = \"https://{address}\"\nname = \"Orbis\"\n\
         listen = \"{address}\"\n[identity_provider]\nissuer = \"{}\"\nclient_id = \"{CLIENT_ID}\"\nca_file = \"{}\"\n\
         [access]\nadmin_group = \"khairan-admins\"\n{policy}",
        data.display(),
        fake.issuer,
        authority.display(),
    );
    let config = load(&folder.file("config.toml", &text, 0o600), Some(SECRET.into())).unwrap();
    let loopback: Resolve = Arc::new(|_host: &str, port| Ok(vec![SocketAddr::from(([127, 0, 0, 1], port))]));
    let client = outbound(&config, khairan_server_outbound::Limits::default()).unwrap().resolving_with(loopback);
    let mut store = Store::open(&config.data_dir).unwrap();
    store.limit_storage(config.storage);
    let seed = Seed { store: &store, issuer: &fake.issuer };
    match seed_name.as_str() {
        "orbis" => orbis(&seed),
        "large" => large(&seed),
        "crowd" => crowd(&seed),
        "limits" => limits(&seed),
        "same" => same(&seed),
        other => panic!("no world is called {other}"),
    }

    let team = config.team_settings_file.as_deref().map(|file| Arc::new(team_settings::load(file).unwrap()));
    let info = Info {
        rules: config.rules(team.as_deref()),
        server_id: store.server_id().to_string(),
        name: config.name.clone(),
        public_url: config.public_url.clone(),
        policy: config.policy,
        team_settings: team,
        everyone_creates_projects: true,
        old_after_days: None,
    };
    let data = Data::new(store);
    let log: Log = Arc::new(|line| eprintln!("{line}"));
    let clock: Clock = Arc::new(SystemTime::now);
    let sign_in = oauth::router(&config, Provider::new(&config, client), data.clone(), log.clone(), clock.clone());
    let limits = Limits::default();
    let app = app(&info, data, sign_in, clock, &limits, log, Default::default());
    let (tls, _) = provider::certified(vec![address.ip().to_string()]);
    let acceptor = TlsAcceptor::from(Arc::new(tls));
    tokio::spawn(serve(listener, app, Some(acceptor), limits, std::future::pending()));
    println!("SERVER https://{address}");

    let closed = tokio::task::spawn_blocking(|| std::io::copy(&mut std::io::stdin(), &mut std::io::sink()));
    closed.await.unwrap().unwrap();
}
