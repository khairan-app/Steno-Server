//! The rules the operator sets in the configuration, as the server last ran with them: one that
//! changed is an event of the log (#40). The log holds numbers and words of a closed list, never the
//! name of a group.

use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};

use crate::audit::{Action, Record, append};
use crate::value::hex;
use crate::{Error, Interface, StorageLimits, Store, Time};

/// The rules that change what people can do, or what is kept about them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rules {
    pub transcripts_allowed: bool,
    pub min_sync_interval_s: u64,
    pub project_creators: Creators,
    pub audit_retention_days: u32,
    pub sign_in_days: u32,
    pub max_file_bytes: u64,
    /// What a project, a person and the server may hold.
    pub storage: StorageLimits,
    /// The groups allowed to sign in; `None` lets everyone the provider knows.
    pub allowed_groups: Option<Vec<String>>,
    /// The group whose members administer; `None` when no group does.
    pub admin_group: Option<String>,
    /// The digest of the team settings handed out; `None` when there are none.
    pub team_settings: Option<String>,
}

/// Who may create a project besides the administrators.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Creators {
    Everyone,
    Administrators,
    Groups(Vec<String>),
}

/// What an event says of a rule.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PolicyChange {
    pub(crate) rule: &'static str,
    pub(crate) was: Said,
    pub(crate) now: Said,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Said {
    Number(u64),
    Word(&'static str),
}

const WORDS: [&str; 8] = ["yes", "no", "everyone", "administrators", "some_groups", "none", "one_group", "some"];

impl Said {
    pub(crate) fn text(self) -> String {
        match self {
            Self::Number(number) => number.to_string(),
            Self::Word(word) => word.to_owned(),
        }
    }

    /// What was kept, without the digest that only tells two values of one word apart.
    fn kept(kept: &str) -> Result<Self, Error> {
        let said = kept.split_once(':').map_or(kept, |(word, _)| word);
        let word = WORDS.into_iter().find(|word| *word == said).map(Self::Word);
        word.or_else(|| said.parse().ok().map(Self::Number)).ok_or(Error::Corrupt("a kept rule"))
    }
}

impl Rules {
    /// Each rule: its name, what an event says of it, and what is kept to see that it changed.
    fn each(&self) -> [(&'static str, Said, String); 12] {
        let plain = |rule, said: Said| (rule, said, said.text());
        let held = |limit: Option<u64>| limit.map_or(Said::Word("none"), Said::Number);
        let creators = match &self.project_creators {
            Creators::Everyone => plain("project_creators", Said::Word("everyone")),
            Creators::Administrators => plain("project_creators", Said::Word("administrators")),
            Creators::Groups(groups) => listed("project_creators", "some_groups", groups),
        };
        let allowed = match &self.allowed_groups {
            None => plain("allowed_groups", Said::Word("everyone")),
            Some(groups) => listed("allowed_groups", "some_groups", groups),
        };
        let admin = match &self.admin_group {
            None => plain("admin_group", Said::Word("none")),
            Some(group) => listed("admin_group", "one_group", std::slice::from_ref(group)),
        };
        let team_settings = match &self.team_settings {
            None => plain("team_settings", Said::Word("none")),
            Some(digest) => {
                let (rule, said, _) = plain("team_settings", Said::Word("some"));
                (rule, said, format!("some:{digest}"))
            }
        };
        [
            plain("transcripts_allowed", Said::Word(if self.transcripts_allowed { "yes" } else { "no" })),
            plain("min_sync_interval_s", Said::Number(self.min_sync_interval_s)),
            creators,
            plain("audit_retention_days", Said::Number(self.audit_retention_days.into())),
            plain("sign_in_days", Said::Number(self.sign_in_days.into())),
            plain("max_file_bytes", Said::Number(self.max_file_bytes)),
            allowed,
            admin,
            team_settings,
            plain("max_project_bytes", held(self.storage.project)),
            plain("max_person_bytes", held(self.storage.person)),
            plain("max_server_bytes", held(self.storage.server)),
        ]
    }
}

/// A rule that names groups: an event says `word`, and what is kept tells one set from another
/// without holding their names.
fn listed(rule: &'static str, word: &'static str, groups: &[String]) -> (&'static str, Said, String) {
    let mut groups: Vec<&str> = groups.iter().map(String::as_str).collect();
    groups.sort_unstable();
    groups.dedup();
    // A value holds no line break (configuration), so one list reads one way only.
    let digest = hex(&Sha256::digest(groups.join("\n")));
    (rule, Said::Word(word), format!("{word}:{digest}"))
}

impl Store {
    /// Keeps the rules the server is about to serve with, and writes in the log each one that is not
    /// what it was, in one transaction. A rule seen for the first time writes nothing.
    pub fn keep_rules(&self, now: Time, rules: &Rules) -> Result<(), Error> {
        self.transaction(now, |tx| tx.keep_rules(rules))
    }
}

impl crate::Tx<'_> {
    fn keep_rules(&self, rules: &Rules) -> Result<(), Error> {
        for (rule, said, keep) in rules.each() {
            let was: Option<String> = self.db.query_row("SELECT value FROM policy WHERE key = ?1", [rule], |r| r.get(0)).optional()?;
            if was.as_deref() == Some(keep.as_str()) {
                continue;
            }
            if let Some(was) = was {
                let change = PolicyChange { rule, was: Said::kept(&was)?, now: said };
                let record = Record { policy: Some(change), ..Record::new(Action::PolicyChanged, Interface::Admin) };
                append(&self.db, self.now, &record)?;
            }
            self.db.execute(
                "INSERT INTO policy (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = ?2",
                params![rule, keep],
            )?;
        }
        Ok(())
    }
}
