# khairan-server design

**Status: the configuration, the HTTP service, what the server keeps (`crates/khairan-server-store`:
sections 4, 6, 7 for tokens, and 9), the sign-in of the app (sections 5 and 7) and the reads it asks
for, the browser's session, and the web pages for projects, their members, a person's account and the
administration are implemented**. A meeting is shared and updated through the API (section 7), which the app
cannot do yet, and the pages show no meeting. What the maintainer decided (decision D-009 of the app
repository, the design validated on 2026-12-12, the answers of 2026-12-26 and 2026-12-27) is marked
**Decided** or **answered**; everything else is a **Proposal** and may change. The questions that came
before any code were answered on 2026-12-27, so the first slice (section 14) can be built. The
[Open questions](#open-questions) that remain need an answer before the parts they touch are built.

The API between the app and the server is settled: it is [§13 of the app's `docs/contracts.md`](https://github.com/khairan-app/khairan/blob/main/docs/contracts.md#13-company-server),
called **the contract** below. This document does not repeat it; where the two differ, the contract is
right.

Examples use a made-up company, Orbis (`orbis.example`), and made-up people.

## Contents

1. [Goals and non-goals](#1-goals-and-non-goals)
2. [Guarantees and where they are enforced](#2-guarantees-and-where-they-are-enforced)
3. [Overview](#3-overview)
4. [Storage](#4-storage)
5. [Authentication](#5-authentication)
6. [Rights](#6-rights)
7. [Sharing and sync API](#7-sharing-and-sync-api)
8. [Team settings](#8-team-settings)
9. [Audit log](#9-audit-log)
10. [MCP server and the company's AI](#10-mcp-server-and-the-companys-ai)
11. [Web interface](#11-web-interface)
12. [Packaging and code reuse](#12-packaging-and-code-reuse)
13. [Threat model](#threat-model)
14. [Order of work](#14-order-of-work)
15. [Open questions](#open-questions)

## 1. Goals and non-goals

**Decided** (D-009):

- A company hosts the server on its own infrastructure. The Khairan project operates no server,
  receives no data, collects no telemetry, and the server never calls it.
- The app sends a meeting or a project to the server on the user's action (a button). The user's
  AI agent still only reads.
- Scope: sign-in through the company's identity provider (SSO); teams; read and write rights on
  projects; adding and removing people; subscription to projects with a periodic fetch (every
  30 minutes or more) and a sync button; the company's own AI; a web interface for employees and
  administrators.
- Shape: **a store of `.khairan` files with sign-in and rights**, not a real-time sync. The `.khairan`
  format already exists in the app (zip archive, share id, a meeting or a whole project, updates,
  merge, optional password, never audio). Inside, `manifest.json` still says `"format": "steno"`,
  version 1.
- People and groups come from the company's directory (OIDC, then automatic provisioning). The
  server maps groups to three roles per project: reader, contributor, owner. Adding people by hand
  stays possible for small teams.
- A meeting recorded by several colleagues is recognised and linked, not duplicated.
- The server hands out team settings, which can only narrow, as a settings import does today.
- A read-only MCP server on the server, filtered by each person's rights.
- At first, only the person who shared a meeting changes what they shared; an owner of the project may
  remove it (Q12).
- The company's AI in two places: on the computer, to write summaries without an agent CLI (done
  in the app repository), and on the server, to answer questions about shared meetings within the
  asker's rights.
- The employee web view reuses the app's Svelte interface, to read, search and ask, never to
  record. The administrator view is new.
- Not sold: no licence key, no paid edition. Licence: PolyForm Shield 1.0.0.

**Non-goals** (Proposal, following from the above):

- No audio, ever, in any form (file, stream, features, embeddings of audio).
- No real-time collaboration, no co-editing, no live meeting view.
- No recording or transcription on the server.
- No federation between servers of different companies.
- No hosted offering, no multi-tenant mode: one server serves one company.
- No editing of shared content on the server (web view included) in the first versions. Withdrawing from the
  pages what one shared (#69) takes a meeting away and changes none.

**Also non-goals** (**decided on 2026-12-27**):

- **No statistic about a person** (#125): the server computes no ranking, count or activity report per
  person, in any interface. Section 9 says what the audit log is for.
- **No access without an account in the company's directory** (#113): no guest account of the server's own,
  no invitation with a password. A contractor gets access by being a guest in that directory.
- **No link that gives access** (#113), public or secret: the address of a project or a meeting is only an
  address, which asks for sign-in and rights like any other. Sending a meeting to someone outside
  stays an export from the app, by its author's own means.
- **No e-mail, and no notification sent anywhere** (#103): what changed for a person is shown in the app and
  on the server's pages. So the identity provider and the company's AI stay the only hosts the server
  calls (G9).
- **No automatic deletion of shared meetings** (#100): see Deletion, section 4.
- **No legal hold** (#127): nothing keeps a meeting that the person who shared it, or an owner, removes. A
  company that has to keep everything during a dispute keeps its own backups (section 4), under its own
  responsibility.
- **No list of words that block a share by its text** (#120): it would recognise words and not what is
  confidential, and pass for a protection. Titles are still checked (G3).
- **No project shown to people who are not in it, and no request to join** (#130): the name of a project can
  already say too much.

**Why a server, and not a shared folder.** `.khairan` files in a folder of the company's drive already
have a sign-in, access rights and one place to fetch from. The server exists for what a folder cannot
do, and that comes first: a removal that deletes the copies already fetched (G8), an entry that only
the person who shared it changes, files checked before they are stored (G1, G3, G4), a log of who read
what (G7). Search and questions across projects come after.

## 2. Guarantees and where they are enforced

The app is the first line: it knows what is confidential, what is an aside, and what the user
ticked. The server is a second line: it refuses what it can recognise, so that a bug or an old
version of the app cannot store something it must not. Client-side items are built in the app
repository; this table lists them so that nothing falls between the two repositories.

| # | Guarantee | App (app repository) | Server (this repository) | Server test (Proposal) |
|---|---|---|---|---|
| G1 | No audio on the server | Sends only `.khairan` files, which never hold audio | Accepts only a `.khairan` file whose archive holds exactly `manifest.json`, `project.json` (project file) and the listed `meetings/<uuid>.json`; any other entry, any non-JSON entry, any other upload refuses the whole file. No other endpoint takes a file. | `upload_rejects_extra_entry` (an `.m4a`, `.ogg`, `.wav` or random bytes added to a valid file), `upload_rejects_non_zip` |
| G2 | Nothing sent without the user's action | Sends only when the user presses for it; the periodic fetch never shares, updates or withdraws, and a shared meeting that changed is only offered for an update (section 7) | Never asks the app for content; the sync feed only lists what to fetch | (app repository) |
| G3 | No confidential meeting or project, no aside | Export already refuses confidential meetings and projects, and leaves asides out | Refuses a project file whose template is confidential; refuses a meeting whose title holds an excluded word of the team settings that apply to that project | `upload_rejects_confidential_template`, `upload_rejects_excluded_title`, `move_rejects_excluded_title` |
| G4 | Transcript only when ticked, and never when forbidden | Transcript unticked by default; the box is hidden when the server forbids it | Refuses `segments`, `notes`, `chapters` or `speakers` when `manifest.transcript` is false; refuses any of them, and `transcript: true`, when the policy forbids transcripts | `upload_rejects_segments_without_flag`, `upload_rejects_transcript_when_forbidden` |
| G5 | The company's AI never gets a confidential meeting | D-001: only the local adapter may summarize a confidential meeting; the company's AI is a non-local adapter | Follows from G3: the server never holds one | (app repository) |
| G6 | An administrator reads a project only as a member | — | One authorization function for every read (API, sync, web, MCP, AI); the administrator role is never an input to it | `admin_non_member_cannot_read_*`, one per interface |
| G7 | Who read or shared what is logged | — | Every content read and every share, update or withdrawal writes an audit event in the same transaction as the response is decided | `every_read_is_audited`, per interface |
| G8 | Removal is enforced | Deletes the copies it fetched when the sync feed no longer lists them, or when the server says the account is closed | Rights are checked on every request (no cached grant); the next sync no longer lists the project's meetings; a closed account is answered as such | `removed_member_refused_at_once`, `removed_member_sync_lists_nothing`, `closed_account_refresh_says_so`, `unsigned_token_is_a_plain_refusal` |
| G9 | No outbound call to the project | The app contacts no host but the configured server for this feature | One HTTP client factory, allowed only the hosts the operator configured (identity provider, AI); no project host in the code; web pages load nothing from outside the server, and hold no absolute address but those a list names with its reason | `no_outbound_host_but_configured` (a test resolver that fails on any other host), `no_project_host_in_sources` |
| G10 | Khairan works without a server | Server settings are optional; no feature of the app needs them | — | (app repository) |

G1 and G4 cover the fields the server knows. A field that was added to the format after the server was built is
ignored, as the contract says (Between versions), and left out of the file it keeps. Section 7 (Upload checks) says
what G1 does not see.

Of the server's side, G1, G3 and G4 hold on the three routes that take a file, those of a meeting and that of a whole
project (#43). Their tests are those of the table, on the reading of a file, and on the routes `upload_rejects_audio_api`,
`upload_rejects_confidential_api`, `upload_rejects_transcript_api` and `upload_rejects_password_api` for a meeting,
`a_project_is_held_to_what_a_meeting_is` and `a_server_without_transcripts_takes_a_project_without_them` for a project.
Moving a meeting takes no file: its title is looked at again (`move_rejects_excluded_title`).

Every server test above is written in the pull request that implements the guarantee (`AGENTS.md`).

## 3. Overview

```
 Employee's computer                       Company infrastructure
 ┌──────────────────────┐                 ┌───────────────────────────────────────────┐
 │ Khairan app          │   HTTPS (API)   │ khairan-server                            │
 │  audio, transcription├────────────────►│  API (share, sync, settings)              │
 │  stay here           │                 │  web view (employees) + admin view        │
 │  share button, sync  │                 │  MCP endpoint (read-only)                 │
 └──────────────────────┘                 │  audit log                                │
 ┌──────────────────────┐   HTTPS (web)   │                                           │
 │ Browser              ├────────────────►│  storage: database + .khairan files       │
 └──────────────────────┘                 └──────┬───────────────────────┬────────────┘
 ┌──────────────────────┐   HTTPS (MCP)          │ OIDC (sign-in)        │ HTTPS (optional)
 │ User's AI agent      ├────────────────►       ▼                       ▼
 └──────────────────────┘                 Company identity provider   Company AI endpoint

                     Nothing goes to, or comes from, the Khairan project.
```

The server is one process (Proposal): an HTTP service with the API, the web interface and the MCP
endpoint, a database, and a directory (or bucket) of `.khairan` files. TLS is terminated either by
the company's reverse proxy or by the server itself.

## 4. Storage

**Proposal.**

- **Files written again** (**decided on 2027-01-02**, #43). Each shared meeting is stored as a `.khairan` file that
  the server writes from what it read of the one received, never as the bytes received (section 7, Upload checks). It
  is addressed by its SHA-256. The app's import reads it as any other, so the sync serves these bytes and the app
  imports them with its existing rules (updates by `exported_at`, narrowing of project templates, merge). One current
  version per meeting: an update replaces the previous file, which is deleted. No version history (privacy: a withdrawn
  or corrected sentence must not linger).
- **The template of a project is a file too** (#43): a project file without a meeting, written by the server from the
  last one an owner shared, addressed by its SHA-256 and named by one row (`project_template`). It holds the project's
  base context, so it is content: read by the members, each read an event, in no log line, and gone with the project.
  One version, as for a meeting.
- **Metadata in a database**: the server's own id, people, groups, projects, role grants, shared meetings (their own
  id, share id, who shared it, project, current file hash, `exported_at`, whether the transcript is in it, start and end
  times), links between recordings of the same meeting, devices and tokens, policies, team
  settings, the audit log.
- **A derived index** for search and for the MCP and AI features: the parsed text of each meeting
  (title, summary, decisions, actions, and the transcript when shared), rebuilt from the files at
  any time. It is never the source of truth.
- **Database engine** (**decided**, Q7): SQLite (WAL mode) in a single data directory, next to the files. A share
  is a button press, a sync is a read every 30 minutes per person, so one SQLite
  file serves thousands of people, and a small company backs up one directory. Every content read
  writes its audit event, so writes are frequent, small and short, not rare: see
  [Audit writes under load](#audit-writes-under-load). All access to the data goes
  through one crate, which is where PostgreSQL would be added if a company needed several server
  instances.
  High availability is not a goal of the first version: one server, no automatic standby.
- **Encryption at rest** is the operator's (disk or volume encryption). The server does not add its
  own layer in the first versions: the key would sit on the same host.
- **Deletion**: a withdrawn meeting, a deleted project or a person's data removed on request
  deletes the files and the index entries at once; the audit log keeps ids, not content. A closed
  account keeps its id and those of its devices (section 7), also once its name is erased (Q26). The
  database overwrites with zeros what is removed from it (`secure_delete`).
- **How long** (**decided on 2026-12-27**, #100): a shared meeting stays until somebody removes it: the person
  who shared it, or an owner of the project, who may also delete the project. No date and no setting
  deletes one. Team settings do not either, nor do they shorten what computers keep (section 8), and the operator's
  documentation says it. A transcript that the app purges on its author's computer changes nothing here:
  the app sends nothing without the person's action. Only the audit log has a retention (section 9).
- **Which AI wrote a summary is not looked at** (**decided on 2026-12-27**, #123): the app leaves the AI
  and the model out of the files it sends to a server. The server does not count on it: a file that holds
  them keeps them, and they are in no column, index, page, answer or log line.
- **Backups**: made and restored by the server itself, see below.

### The data directory

Mode 700, and refused when others than its owner can reach it; its files are 600. One server process
holds it at a time, through a lock on `lock`.

- `server.db`: SQLite in WAL mode with `synchronous = FULL`, so that a removal that was answered
  survives a power cut. Migrations are numbered and applied in one transaction; a database written
  by a newer version is refused and left as it is. Ids are random UUIDs, times are milliseconds
  since 1970 in UTC.
- `token.key`: signs the refresh tokens (section 7). **It is backed up with the database**: the server
  refuses a database that lost it, and a new key would stop closed accounts from being told apart. It
  signs nobody in: a refresh token is accepted only when its hash is the one the database holds.
- `directory.key`: encrypts the identity provider's refresh tokens (section 5). **It is in no backup**;
  without it the server makes another, and people sign in again.
- `files/`: the shared files, each named by its SHA-256. A file is written beside, flushed and
  renamed before the database names it, and removed after the database stopped naming it, so a crash
  can only leave an unused file. Those are removed at start. Files without any database are refused,
  never removed.

Version 1 of the schema holds what the first slice needs: the server, people, devices, tokens,
projects, grants to people and groups, the chosen groups, shared meetings, subscriptions and the audit log. Links between
recordings, policies, team settings and the search index, with the titles it needs, each come in a
later migration.

**Beside a running server**, the operator's commands use a narrow handle: it takes no lock, asks for
exactly this version of the schema, migrates and sweeps nothing, and creates nothing in the data
directory but `last-backup`, the time of the last backup that ended, which the metrics say. Content leaves through it in two ways, a backup and an export. Each of its writes to the database, the
first administrator, a backup or an export, with its audit event, is one SQLite transaction, serialised with the
server's, so the chain keeps one head. It tries often for the write lock: a busy server leaves only short moments
between two commits.

### Backup, restore and check

**`khairan-server backup <new folder>`**, beside a running server or not. The folder must not exist;
it is made for its owner alone, and cannot be inside the data directory. It holds:

- `server.db`, a snapshot that SQLite makes itself (`VACUUM INTO`), never a copy of the file;
- `files/`, the files the snapshot names, each checked against its hash while it is copied. A meeting
  withdrawn since the snapshot leaves the copy, once the live database says so; one updated since is
  copied as it is now. A file that is missing while its entry still names it, or that does not match
  its hash, fails the backup;
- `token.key`;
- `complete`, written last, with the time of the backup. A folder without it, left by a crash or a
  full disk, is not a backup: `restore` and `check` refuse it. A command that fails removes it.

The log gets `backup_made`, by the operator, **before the first file is written**, as for an export:
if it cannot be written, there is no backup (G7, **decided on 2026-12-27**, Q48). The event is in the
log of the server and in the copy, so that a restored server says when its backup was made. It stays
when the backup then fails. A backup refused before it begins (a folder that is there or inside the
data directory, a server never started, a database of an earlier version) writes none. A full disk is
said as such, and nothing is left of the folder.

A backup an hour is 8,760 events a year, about **1.3 MB** of database (146 bytes each, indexes
included: `measure.rs`, on the laptop of the other measures). They are of the log's own kind, with
`restored`, so that a search of what was read or shared does not meet them. Unfiltered, the log shows
them: 24 a day, half a page.

No lock is held while it lasts. **It holds no token, no session nor the hash of one**: the `token`,
`session` and `provider_token` tables are emptied, their bytes overwritten, and every device is marked signed out. The devices themselves stay,
so that the old token of a closed account is still answered as one. The provider's client secret is
not in the data directory. A test fails for a new table until it is said to be kept or emptied.

**What a stolen backup gives**: every shared meeting, the names and addresses of the people, who may
read what and the audit log; and, with `token.key`, the power to forge a refresh token that signs a
device listed in it out of the live server, or that is answered that an account is closed. Never to
sign in. The operator treats a backup as the data directory itself (encrypted storage, few readers).
After a theft: treat those meetings as disclosed, and tell whoever has to be told. The key calls for
nothing more: a device signed out that way shows in the audit log as `token_reused`, and its person
signs in again. There is no command that replaces the key, since a new one would stop the closed
account answer for every token already issued.

**`khairan-server restore <folder>`**, with no server running, into a data directory that holds
nothing. Before anything is written: the backup is finished, its schema is no newer than the binary,
every file matches its hash, the key is there and the audit chain holds. What it writes is taken whole
or not at all: the database comes last, and a data directory where a restore was cut is refused at
start. Then every device is signed out, and the audit log gets `restored` with the time of the backup
(G7). The `server_id` stays.

**What a restore brings back**, printed by the command: this is the server as it was at the backup.
People removed from a project since then can read it again, accounts closed since then are open
again, names erased since then are back, meetings withdrawn or removed since then and projects deleted since then are back, and a
project archived since then takes meetings again (G8): the owners have to look. The audit events
written since the backup are gone, unless they were exported.

What a person sees after it (contract, sync):

| Since the backup | On their computer |
|---|---|
| Nothing changed | The app is signed out and asks to sign in; nothing is deleted, and the copies go on being updated |
| A meeting was shared | Not listed any more: their copy is **deleted** at the next sync, after they sign in again. Who shared it shares it again, as a new entry |
| A meeting was updated | The earlier version is listed again, and the app fetches it |
| A meeting was withdrawn or removed, its project deleted, or they unsubscribed or were removed | It is listed again and fetched again |
| Their account was closed before the backup | The app is still told it is closed, and deletes its copies |
| Their account was closed since | The account is open again until it is closed again |
| Their name was erased since | It is back, on an account as it was at the backup, until it is erased again |
| They signed in for the first time since | The server does not know them: a new person, with another `person_id`, so the app deletes nothing and the old copies stay |

**`khairan-server check`**, on the data directory, beside a running server or not, or on a backup
folder: rows against files and hashes, files that nothing references, the database's own integrity,
the key and the audit chain. One line per damage, by id or number, never a title or a name; exit code
1. It changes nothing.

### Export

**`khairan-server export-all <new folder>`**, beside a running server or not, is how a company takes
with it what it shared (#119): files the app opens without any server. The folder is made as a backup's
is. It holds:

- `projects/<project id>/project.khairan`, the project's template, when it has one: the app opens it as a project
  without a meeting;
- `projects/<project id>/<entry id>.khairan`, each stored file byte for byte, checked against its hash
  while it is copied. The entry's id and not the share id: two people may have shared the same file into
  one project. No title and no name is in a path;
- `export.json`, **written last**: what says that the export is whole. It starts with `version` (1),
  `made_at`, `server_version` and `server_name`, then `projects`: `id`, `name`, `archived`; `template`, the
  path of that file or `null`; `groups`
  (the groups of the directory with a role there: `id`, `name`, `role`); `members` (`id`, `name`,
  `email`, `account_closed`, `role`, the one they have; `direct_role`, the one given by name or `null`;
  `ends_at`, when that one ends or `null`; who holds a role that had ended is not listed for it;
  `through_groups`); `meetings` (`entry_id`, `share_id`, `file`, `shared_by`, `uploaded_at`, when this
  version was sent, `exported_at`, `started_at`, `ended_at`, `transcript`, `same_as`, the entries that are of the same meeting).
  Times are RFC 3339 in UTC.
  It is **for people and scripts to read, not a format to import**: nothing reads it back.

It holds no audit log (`audit export` does that), no device, sign-in, key or token: it is made from a
snapshot signed out as a backup is, which is removed before `export.json` is written.

The log gets `everything_exported`, by the operator, **before the first file is written**: if it cannot
be written, nothing is exported (G7). The event stays when the export then fails. The administrator role
has no button for it: it is for who already has the host.

No lock is held while the files are copied. A meeting withdrawn or a project deleted while the command
runs is not in the result, `export.json` included, and one updated meanwhile is copied as it is now:
the live database is asked about each one again as the list is written. A file that is missing or does
not match its hash, or a full disk, fails the command, which removes the folder.

**An export that succeeds holds every meeting that was on the server from the start of the command to its end**,
wherever it was moved meanwhile: to a project that was there, to one created since, or several times. It is in the
project where it was when the command started. When that project was deleted since, the project is still in the
result, with its name and members of then, no template, and only the meetings that had left it. A deleted project
that no meeting had left is not in it. What is shared or created while the command runs is not in it
(`a_meeting_moved_meanwhile_is_in_it`, `a_meeting_moved_then_withdrawn_is_not_in_it`).

It is not a backup: `restore` does not take it.

Measured by `measure.rs` on a 14-core ARM laptop with an SSD (release build, macOS, where each file
waits for the drive): **100,000 meetings of 100 kB, 10 GB, in 14 minutes**, with a memory peak of
15 MB, as for 2,000 meetings (14 MB). `export.json` is then 42 MB. Not measured on Linux.

### Updates

Before `serve` brings the schema to a newer version, it copies the database, signed out like a backup,
to `server.db.before-update` in the data directory, over the copy of the update before, and says so.
The copy takes the size of the database again; without the room the server does not start and nothing
is changed. It holds what may be withdrawn later, so it is removed **30 days** after it was made. A
migration cut halfway leaves the previous schema. Undoing an update is restoring the backup made before
it: a newer database is refused by an older server and left as it is.

### A disk that fills up

Under **1 GiB** free, the server takes no new file: sharing is refused, reading, withdrawing and the
audit log go on. It is a constant, not a key: a file is at most 32 MB and an event under 1 kB, so 1 GiB
leaves a large company reading for weeks while the operator makes room. Somebody who means to fill it is slower than the
operator, and named in the log: 150 MB a day by moving meetings (section 4), 100 MB by other changes at 120 a minute, and
some 400 MB for each computer that asks for files as fast as it may. So a move does not look at the free space. **If an audit event cannot be
written, nothing is read** (G7), and a failed write leaves no temporary file and no half entry.

The free space is looked at before a share writes its files, and what others are writing is not counted. Two projects
that arrive together can both pass and leave a little less than 1 GiB: by what the server holds in memory of the files
it receives at most, 128 MB (section 12).

**Storage limits** (**decided on 2026-12-27**, #108): the operator may set how much a project, a person and
the whole server hold, with `max_project_mb`, `max_person_mb` and `max_server_mb` under `[policy]`, in
megabytes of 1,048,576 bytes. The three are optional and **none is set by default**: the 1 GiB above protects
every server already. A value that could not take one file of the largest size is refused at the start.

- **What counts** is the size of the shared files as stored: those of the project, or those the person shared
  in every project, archived ones included. Two entries of the same bytes count twice, so that what one person
  reads of a limit does not depend on the others.
- **A share or an update that would pass a limit is refused**, stores nothing, and says which limit it was:
  `409 storage_full` with `"limit": "project"`, `"person"` or `"server"`. The reserve above answers the same,
  with `"server"`: who shares reads that the server is full, not that it is broken, and the operator's log and
  metrics tell the two apart.
- **A whole project counts as a whole** (#43): what its meetings add, less what they replace, in one transaction. The
  order of its meetings decides nothing, and one that has no room refuses the file.
- **A template counts in no limit** (#43). There is one for a project, under **250 kB**: its context has 60,000
  characters at most, and no character takes more than four bytes
  (`the_longest_template_takes_so_much_and_no_more`). A thousand projects with the longest hold a quarter of a gigabyte.
  The 1 GiB above holds for it as for any file.
- **Moving a meeting** (#43) changes what two projects hold, and neither what the person nor what the server does: the
  target project's limit alone is looked at. **Provisional**: see section 7.
- **It deletes nothing.** Lowering a limit below what is stored only stops what is new. An update no larger
  than the file it replaces is taken, and so is an unchanged file. An owner who updates what somebody who left
  had shared is held to the project's and the server's limits, not to their own.
- **Reading, withdrawing, the sync and the audit log never depend on a limit.**
- **Who is told what is held**: each person their own, on « Mon compte »; who may share in a project, what it
  holds, and the administrators in their list of projects. Nobody is told what another person holds, the
  administrators neither, and nothing is shown of a limit that is not set.

The size of each file is in the database, and what counts is added up from an index, in the transaction that
stores, so that two shares at once cannot pass together. With no limit set, nothing is added up for a share.
**Measured** (`measure.rs`, same machine as below, busy with other work, load above 40): on a server of 99,900
meetings in 50 projects, 10,000 of them by the person who shares, a share takes 18 to 25 ms at the median
without a limit and 24 to 27 ms with the three, 2 to 5 ms more; adding up the whole server alone, the largest
of the three, takes 2 to 3 ms.

### Audit writes under load

One connection, one durable write per content read: that is the rate of the disk. Measured by
`crates/khairan-server-store/src/measure.rs` (by hand, release build) on a 14-core ARM laptop with an
SSD, shared with other work, on macOS where a commit waits for the drive (`fullfsync`): 50 people
reading from a project of 2,000 meetings while 5 of them ask for their manifest ten times a second. It
times the store, without HTTP.

| | |
|---|---|
| Reads a second | 128 to 200, so 8 to 13 minutes for the 100,000 reads of 50 first syncs |
| A read, 99th percentile | 0.35 to 1.2 s (median 0.25 to 0.33 s), 98 % of it waiting for the write lock |
| A manifest, 99th percentile | 0.35 to 1.1 s |

The first measure found that it did not hold: Rust's `Mutex` let the thread that had just released the
connection take it again, so that some reads waited 30 s and the median manifest 18 s. The store now
serves calls in the order they come (`queue.rs`), and nothing waits for more than its turn. A sync of
this size therefore ends, in minutes, without errors. **If that is too slow** (not measured on a Linux
server), the proposal is to commit the events of the reads that are waiting together, one transaction
for several events, each read still answered after its commit; the log itself would not change.

**Sharing a whole project** (#43) writes as many files as it has meetings, each of which waits for the drive. They are
written between two transactions, under names that nothing knows yet, and nobody waits for them; the second transaction
asks for the rights and the limits again, names the files and writes the rows and the events. Measured on the same
machine (`measure.rs`), with somebody reading all along:

| | In all | In the transaction that writes, so at most what the others wait |
|---|---|---|
| A year of meetings, 950 files of 18 kB, new | 8 to 9 s | 0.15 to 0.19 s |
| The same, each updated | 8 to 9 s | 0.20 to 0.27 s |
| As many as there may be, 2,000 files of 16 kB, new | 17 to 20 s | 0.31 to 0.33 s |
| The same, each updated | 17 to 19 s | 0.37 to 0.43 s |
| The same, nothing changed | 0.11 to 0.12 s | 0.09 s |

Most of it is macOS waiting for the drive, 9 ms a file. A crash in between leaves files that no row names, which the
next start removes; a refusal removes them before it is answered.

**Looking for the same meeting** (#47) reads the times of the whole project at each share. Measured on the same
machine (`measure.rs`), in a project that is full, 2,000 meetings:

| | No two at once | All at once, of one person: 5,000 links | Groups that an update mixes, of one person | The same, of four people, one of whom sends their 500 |
|---|---|---|---|---|
| A meeting updated | 17 ms, 27 ms at the longest | 19 ms, 42 ms | 17 ms, 30 ms | 17 ms, 43 ms |
| All of it, new, in the transaction that writes | 0.26 s, 2,001 events | 0.84 s, 6,998 | 0.48 s, 6,950 | 0.52 s, 9,218 |
| The same, each updated | 0.34 s, 2,001 | 0.83 s, 2,001 | 0.72 s, 11,511 | 0.66 s, **17,891** |
| The same, nothing changed | 0.06 s, 2,001 | 0.52 s, 2,001 | 0.12 s, 2,001 | 0.07 s, 501 |
| The links a sync says | 4 ms | 22 ms | 13 ms | 38 ms |
| What the page of a meeting asks | 3 ms | 2 ms | 3 ms | 2 ms |

Only the first column is like a real project: the others are what a file made for it costs, which its bounds keep low (20
links of the server for a meeting, 5 of them with the meetings of one person, section 7). **The others wait 0.9 s at most**,
and no file writes more than some 18,000 events: 8,750 links that fall, as many that are made, and the 500 meetings. With 100
links for each meeting it was 6.4 s and 190,000 events.

**What one person writes in a day** is bounded too (`events_written`, section 12): 200,000 events by what they share and
move, and the file that goes past it, so 218,000 at most, about **150 MB** (0.7 kB an event, its link and its indexes
included). That is twelve files of the last column, and the others wait 8 s in all; or a hundred of the second, which write
little and take their time: 83 s in all, 0.9 s at a time. A full project sent and then updated whole eighty times in the day
is within it.

**Deleting a project** of 2,000 meetings with files of 50 kB, on the same machine, holds the connection
for **0.3 s**, once: 5 ms up to the commit, the rest removing the files. They go before the connection
is let go, as after a withdrawal: otherwise a share of the same bytes could name a file a moment before
it is removed. A crash between the commit and the last file leaves unused files, which the next start
removes.

**The pages of the audit log** (section 9), over **a million events** on the same machine, what is
looked for being few and among the oldest:

| | |
|---|---|
| A page, whatever its filter | 0.07 to 0.9 ms |
| A page of one person's events, with the write of the request | 5 to 16 ms, nearly all of it the commit |
| Verifying the chain | 1.0 s; reads meanwhile take 14 ms at the 99th percentile, 17 ms at worst |
| Downloading the whole log | 1.6 s without HTTP; reads meanwhile take 12 ms at the 99th percentile, 16 ms at worst |
| A page of one's own part, for somebody with 50,000 events of their own and 1,000 about them | 2 ms (#117) |
| A page of the 2,000 meetings one shared, and who received one that is read a lot | under 1 ms |
| Downloading those 51,000 events | 1.9 s without HTTP; reads meanwhile take 32 ms at the 99th percentile, 38 ms at worst, on a machine that was busy with other things |
| « Personnes » for 5,000 people with 3 computers each, 50 groups of which each is in 3, 260,000 sign-ins | 37 ms, on a machine that was busy with other things (#72) |

A page holds the writing connection; verifying and downloading use the read-only one. The pages have
four indexes of their own, and they cost: the database of that million events is 510 MB with them and
257 MB without, and writing it a thousand events to a commit takes 110 s rather than 22 s, so about
90 µs an event. A fifth, on the person an event is about, holds only the events that have one: writing
readings takes the same with it and without. A read of a file commits on its own, which takes milliseconds: what the indexes add
to it was not measured apart.

### Who a name in a meeting is

**Decided on 2026-12-27** (#102), to build with the page « My actions »: in a `.khairan` file people are free text, and
**each person declares the names that are theirs**, starting from the one the directory gives (« Léa », « L.
Martin »). The match is exact on those names. The server guesses nothing and proposes nothing, writes nothing
into the files, and a declared name gives no access: it only says which actions, among the meetings a person
may read already, are shown as theirs.

### Data model (Proposal)

| Entity | Fields (main ones) |
|---|---|
| `server` | `server_id` (UUID, made with the database) |
| `person` | id, OIDC issuer + subject (unique), display name, email, closed at, server role (`member` or `admin`), source (`oidc`, `scim`, `manual`) |
| `directory_group` | id, value the provider sends, name people read: the groups an administrator chose |
| `group_member` | person, group |
| `project` | id, name, created by, created at, archived at, policy overrides |
| `project_template` | project, file hash: the last template an owner sent. No row when there is none |
| `project_grant`, `group_grant` | project, person or group, role (`reader`, `contributor`, `owner`), granted by, at |
| `shared_meeting` | id (the entry of the contract), share id, shared by (person), project, file hash, `exported_at`, uploaded at, transcript included, started at, ended at, when it was over (its end, or that of its last sentence), title (for the index only). Unique: (shared by, share id) |
| `same_meeting` | two shared meetings, and what is said of them: linked by the server, linked by a person, or told apart. Who said it is in the log |
| `subscription` | person, project |
| `device` | id, person, name given by the app, created at, last seen, revoked at |
| `token` | device, hash of the refresh token, expires at, rotated from; deleted once expired |
| `policy` | key, value: the rules of the configuration the server last started with |
| `audit_event` | time, actor, action, object ids (two meetings for a link), project, interface (`app`, `web`, `mcp`, `ai`, `admin`), device |

**A name from outside** that the server shows (a person, a project, a computer) is kept as one line:
control characters and runs of spaces become one space, and the characters that hide text or turn it
around are removed. A project or a computer with nothing left is refused (`invalid_request`). The
server's own name, in the configuration, is refused rather than cleaned.

## 5. Authentication

**Decided**: sign-in through the company's identity provider; people and groups from its
directory (OIDC first, then automatic provisioning).

**Decided on 2026-12-27** (#109): **one identity provider for one server**, in the first version. A second
directory (a subsidiary, contractors) comes in through the first one, as guests. People are still kept by
issuer and subject, so a later version can add one without changing what is stored.

**Proposal**:

- **OIDC only.** The server is an OIDC relying party of the company's identity provider
  (authorization code flow with PKCE). It stores no passwords. People are keyed by issuer and
  subject, never by email (emails change and get reused). Groups come from a configurable claim at
  each sign-in, then from provisioning. So whoever administers the provider decides who holds the
  roles mapped from its groups: the server cannot prevent it, it makes it visible (section 9).
- **How soon a change in the directory applies** (**decided on 2026-12-27**, #84). While a person uses the
  server, it asks the provider about them again, **once every 15 minutes**: at the app's refresh, whose
  access token lasts that long (when the last question is 10 minutes old, so that an app that comes a
  little early is still asked about), and in a browser at the first request after 15 minutes. Groups,
  `access.allowed_groups` and the administrator's group are read again from the answer. Three cases:
  - the provider **refuses** (account disabled, access withdrawn, its token ended), or says that the
    person is outside `access.allowed_groups` or is another subject: the device or the session concerned
    ends, with the event `sign_in_ended`, and the person signs in again if they still can. The app keeps its copies, as for any sign-in that ends: a refusal
    is not a closed account;
  - the provider **does not answer**, or answers without an identity token, or with one that does not
    pass: the last word it gave holds,
    for **one day** at most since it was given. Then the sign-in ends;
  - the provider **gives nothing to ask again with** (no refresh token): the same day holds, so people sign
    in once a day. `docs/operating.md` says how to allow it at the usual providers.

  So nothing the server believes of a person from the directory is ever older than a day, whatever
  `access.sign_in_days` says, which stays the longest a sign-in lasts. An app that was off for longer is
  not signed out before the provider is asked: its answer is a new word.
- **What is asked.** The scope `offline_access`, when the discovery document lists it. A refusal is a
  `400`, `401` or `403` with `invalid_grant`, `access_denied`, `interaction_required`, `login_required` or
  `consent_required`; anything else is silence, a wrong client secret included, so that a mistake of the
  operator does not sign the whole company out. A renewed identity token is checked as at the sign-in
  but for the nonce. One that does not pass (a key not published yet, a wrong signature, another issuer
  or audience, a time from the future, groups left out) says nothing of the person: it is silence. Only
  a token that passes can refuse, by another subject or by `access.allowed_groups`.
- **Nobody waits long.** One question at a time for one sign-in, outside any transaction, and to the
  end even if whoever asked has gone. A request waits 3 seconds at most, then counts it as silence.
  A sign-in that would end without an answer waits as long as the server's requests to the provider
  may take (15 seconds each, three when nothing is kept of its documents).
  A provider that just failed is left alone for 30 seconds, except for a sign-in that would end without
  its answer.
- **The clock.** The day counts from the time written with the word, which a restart keeps. A question
  dated in the future says that the clock was put back: the word is then worth nothing until the
  provider renews it. Residual: a clock put back by less than the time since the last question, while
  the server was not asked, lengthens the day by as much.
- **The provider's refresh tokens** are what this costs: one for each device and each session, kept by the
  server and sent to the provider's token endpoint only. They are encrypted (AES-256-GCM) with
  `directory.key`, each bound to its sign-in, never written in a log, left out of every backup like the
  other credentials, and deleted with the device or the session. A lost or changed key means that
  people sign in again. The provider accepts a token only with the server's own secret. The operator of
  the host has both, as they can already read everything stored.
- **Provisioning (SCIM 2.0)**, **not in the first version** (**decided on 2026-12-27**, #76): people and groups pushed by the
  identity provider. The server asks the directory again every 15 minutes already (above). With it, a
  deactivated person's account is **closed**: every session and device token stops working at once.
  Without SCIM, an administrator closes the account. Until then, what a person removed from the directory
  is signed in on ends as said above, and their app keeps its copies.
- **A closed account can be opened again** by an administrator, so that a mistake or a person who
  comes back is not locked out for good (#159). The person signs in again, and the directory decides
  whether they may (`access.allowed_groups` included). Their roles on projects are kept, as while the
  account was closed. No device and no session comes back: an app that has not asked since the closing
  was never told of it, and its tokens stay dead. The administrator role is not given back: the group
  gives it at the next sign-in, or the operator, who can name an administrator only when no open
  account holds the role. One event, `account_reopened`.
- **The app** signs in as a native app: the server is the OAuth authorization server, sends the
  person to the identity provider, and issues **its own tokens**; the identity provider's tokens
  never leave the server. The flow, the answers and the refusals are in the
  [contract](https://github.com/khairan-app/khairan/blob/main/docs/contracts.md#13-company-server) (Finding the server and signing in); what they ask of the server is in
  section 7. The server's own choices: an access token of 15 minutes, and a maximum lifetime of the
  refresh token (`access.sign_in_days`, 7 by default, 90 at most). Each person sees and revokes their devices; an administrator can
  revoke all of a person's devices.
- **The web interface** uses a server-side session (below).
- **The MCP endpoint** follows the MCP authorization specification: the server is the OAuth
  authorization server, with read-only scopes and the same device and token model as the app.
- **Administrators** are the members of a group named in the configuration, plus a first
  administrator that the operator names on the server's host among the people who **already signed
  in** (`admin bootstrap <person id>`): no e-mail address is ever trusted to name one. A fresh server
  is not open meanwhile: nobody is an administrator until the group or this command says so. The group
  is optional: some providers send no group. The database tells the two apart: the group gives and
  takes its role at each word of the provider, with an audit event for each change, and never touches the one the
  operator named. So leaving the group takes effect as soon as the provider is asked again. Without
  `access.admin_group`, a sign-in changes no role. The command is refused while anybody
  administers, by either way.
- **Small teams**: "adding people by hand" means granting project roles to people who **already signed in
  at least once** (**decided on 2026-12-27**, #133). There is no invitation by e-mail: an address is never
  used to give a right, so nobody gains one by signing in with an address that is not theirs, or that was
  somebody else's before. An owner who does not find a colleague asks them to sign in first, and the page
  says so. There are **no local password accounts** (**decided**, Q8).

### The browser's session

- `GET /sign-in?to=<path>` starts the same trip as the app's, with the same limits. What a trip leads
  to is kept on the server: an app's ends in a code and never in a session, a browser's the other way
  round. `to` is a path of this server and nothing else; anything else lands on `/`.
- The cookie is `__Host-khairan-session`: `Secure`, `HttpOnly`, `SameSite=Lax`, 256 random bits, of
  which the server keeps the SHA-256. A new one at every sign-in; the one the browser brought ends.
- Sessions are kept in the database, so a restart signs nobody out, and emptied from every backup.
- A session ends after **2 hours** without a request (a computer left open), and after **12 hours**
  in any case (a working day: what the provider says of the person is asked again). Constants, not
  keys. The provider usually signs the person in again without a question.
- A closed account's session stops at the next request. The person sees their sessions beside their
  devices and can end each; an administrator who revokes a person's devices ends their sessions too.
- A person stays signed in on 20 browsers and 20 computers at most. A sign-in past it is not refused:
  the one not seen for the longest is signed out, with its event.
- **Two doors that do not open each other.** `/api/v1` is the app's: `Authorization: Bearer`, no
  cookie is ever read. `/web/api` is internal, for the server's own pages and free to change: the
  session cookie, no `Authorization` is ever read. A layer over each prefix sees to it, for paths
  that do not exist too.
- **A change** (anything but `GET` and `HEAD`, which change nothing) needs the cookie, the session's
  CSRF token in `X-CSRF-Token` (given by `GET /web/api/me`, derived from the cookie), and the
  browser's word that the request is ours: `Sec-Fetch-Site: same-origin` or an `Origin` equal to
  `public_url`. At least one of the two must be there, and each one that is must say so. `POST`,
  `PUT` and `PATCH` bodies are `application/json`.

### Signing in with the provider

What the server asks of the provider, and what it accepts from it (`sign_in.rs`):

- A confidential client, registered with the redirect address `<public_url>/oauth/callback`. The
  secret is sent as HTTP Basic, or in the form when the provider takes it no other way. Scopes
  `openid profile email`, and `groups` when the discovery document lists it.
- `state`, `nonce` and the PKCE verifier are 256 random bits each, fresh for each trip, and serve
  once. The routes that start and end a trip also tie it to the browser that started it (section 7):
  `state` alone does not stop someone from having another person finish their sign-in.
- The discovery document and the keys are read at the first sign-in, kept one hour, and read again
  for an unknown key id at most once a minute. A provider that is down fails the sign-in, not the
  server. A reading that failed is remembered for 5 seconds, and those who arrive during one wait
  for its answer: sign-ins do not each ask a provider that is down.
- The identity token: signature RS, PS, ES or EdDSA with a published key; issuer exactly the
  configured one; audience this client and no other; `azp`, when there, this client; `exp` and `iat`
  present, a minute of tolerance; the trip's nonce.
- A person is the issuer and the subject. Name and e-mail address are for display, cleaned to one
  line; nothing is decided from the address (#133).
- Groups come from the configured claim, a list or a single string. A provider that left them out
  for being too many (`_claim_names`, `hasgroups`) fails the sign-in with a message in the log, so
  that nobody silently loses their rights. Groups are not fetched from anywhere else (no UserInfo
  nor directory API), and a claim nested inside another is not read.
- `access.allowed_groups` refuses who is in none of them.
- The browser is told only that signing in did not work; the log names the cause, without a token,
  a code, a name or an address of anybody.

### The person lets the app sign in (question 47)

The browser may already be signed in at the provider: without a question of its own, any program of
the computer could open `/oauth/authorize` and be given a code through that session, without the person
seeing anything. So, once the provider said who the person is, **a page of the server asks**
(`oauth/consent.rs`): the company's name, the person's name as the directory gives it, that the Khairan
app on this computer asks to sign in as them and will read and share what they may, that they refuse
if they did not just press « Se connecter » in Khairan, and two buttons, « Autoriser » and « Refuser ».

- **What the server cannot know**: that it is really the Khairan app, which the page names since the
  request does. The app is a public client (RFC 8252) and any program can ask in its name. The page stops a sign-in that
  happens unseen, not a person who presses « Autoriser » on a request they did not make.
- **Nothing before the press**: no code, no device, no token, no event of the log.
- What waits is in memory, five minutes at most (as long as the app waits), five for a person and
  1,024 in all, and is taken once. It holds what the code will stand for, the provider's refresh token
  included, as a code does: nothing that opens anything on this server.
- It is bound to the browser by a cookie (`__Host-khairan-consent`, `Secure`, `HttpOnly`,
  `SameSite=Lax`, five minutes; two pages of one browser share it) and to the sign-in by 256 random
  bits, in the page's address and in its form. A press is a `POST` that the browser must say comes
  from this server (`Sec-Fetch-Site: same-origin`, or `Origin`), with that cookie and that value. The
  page cannot be framed.
- « Refuser », and a press for an account closed meanwhile, go back to the app as `access_denied`
  (RFC 6749), with one `sign_in_not_completed` line. A page already answered or left too long, a server
  started again, the back button: a sentence, and `sign_in_refused` in the log.
- **A double click has one answer.** It sends the form twice, and Firefox drops the first answer for the
  second: for two seconds the same button of the same page, in the same browser, is given the same
  address again. It makes no second code, counts for one sign-in, and gives nothing to anybody the first
  press did not answer. The app may then see its answer arrive twice, and takes the first.
- A browser signing in to the pages is not asked, and a refresh of the app's tokens is not either.
- The page is HTML without script, drawn by `/oauth/consent.css`. Its policy lets the form go to this
  server and on to the app's loopback address, port included: Chromium applies `form-action` to the
  redirect that follows.

### A person's sign-ins are counted (question 49)

**Ten a minute and a hundred a day for a person**, the app's and the browser's together: nobody reaches
that by hand, and a loop does, each turn writing to the disk and to the log. A sign-in counts once the
provider accepted it for that person and, for the app, once they pressed « Autoriser »: a refusal of
the provider or of the person counts for nobody, so nobody can use up another's share. Past it the
browser gets `429` with a sentence and `Retry-After`, the app `temporarily_unavailable` on its loopback
address, and the log one `limit_reached` line (`sign_ins`) for the window, with the person's id when
the server knows them. A refresh is not a sign-in.

## 6. Rights

**Decided**: three roles per project (reader, contributor, owner), mapped from groups; managing
rights gives no access to content; an administrator reads a project only as one of its members;
at first only the person who shared a meeting changes it, and a project owner may remove it (Q12); removal
stops serving at once.

**Proposal**:

Who may create a project is the company's choice (#9, **decided**): everyone signed in; or, with
`access.project_creators`, the members of the groups it names and the administrators (an empty list:
the administrators only). One yes or no per person is kept from the provider's last word, not the
groups.

Server roles:

- **member**: any person who can sign in (optionally restricted to some groups of the identity
  provider).
- **administrator**: manages people, groups, server policies, team settings, project membership
  and the audit log. **Reads no content by this role.** The administrator view shows project
  names, members and counts, never titles or text of meetings.

**Groups** (**decided on 2026-12-27**, #38). Built, with its pages.

- **The administrators choose which groups of the directory the server knows.** Each is added in the
  administration with the value the provider sends (a name, or the identifier some providers send instead)
  and the name people will read. Only these can be given a role, and the owners of projects see only these:
  the name of a group can say something that not everybody should read.
- **The server keeps nothing of the other groups**, not even that a person is in one, but the two answers it
  already keeps from the configuration (administrator, may create projects).
- An owner gives a group a role in their project, changes it and removes it, as for a person. The members
  shown are the group, its role, and those of it who signed in to this server: the others are not known here.
- **A role gained or lost through a group is an event of the project** (section 9). Losing the last role in a
  project ends the subscription, as a removal does.
- An owner through a group counts as an owner only while they are in it with an open account. The directory
  asks nobody before it changes, so a project can be left without an owner that way: the administration shows
  it, as when an account is closed.
- Removing a group from the list removes the roles it gave, after a page that says in how many projects.
  A project it alone owned refuses it, unless the administrator says it may be left without an owner.
- **The value is compared exactly** as the provider sends it, one line of 256 characters at most, 500
  groups at most. The server shows no value it was not given: what a provider sends for a group is read in
  its own console. A group that stays known to nobody after its people came back has most likely a wrong
  value.
- **Who is in a group is learnt, never fetched**: at a sign-in, and when the provider is asked again
  (section 5). A group just added is known to hold nobody until then.
- A role one has through a group alone is not left nor removed by name (`through_group`): it ends with
  the group's role, or with the group at the directory.
- **One place says the role**: the database view `project_role` gives the person's own role and those of
  their groups, and whatever asks who is in a project reads it, the highest counting. A test reads the
  query plan: an authorization goes through indexes, whatever the number of people.

Project roles (a person's role is the highest of their own grant and their groups' grants):

| Can… | reader | contributor | owner | administrator, not a member |
|---|---|---|---|---|
| see the project's name and members | ✓ | ✓ | ✓ | ✓ |
| read its meetings (API, sync, web, MCP, AI) | ✓ | ✓ | ✓ | ✗ |
| subscribe to it | ✓ | ✓ | ✓ | ✗ |
| share a meeting into it | | ✓ | ✓ | ✗ |
| update a meeting they shared | | ✓ | ✓ | ✗ |
| move a meeting they shared, to a project where they contribute | ✓ | ✓ | ✓ | ✗ |
| withdraw a meeting they shared | ✓ | ✓ | ✓ | ✗ |
| update, withdraw or move what a person who left had shared | ✗ | ✗ | ✓ | ✗ |
| remove someone else's meeting otherwise (Q12) | ✗ | ✗ | ✓ | ✗ |
| update or move someone else's meeting otherwise | ✗ | ✗ | ✗ | ✗ |
| read the project's template | ✓ | ✓ | ✓ | ✗ |
| set or replace the project's template (#105) | ✗ | ✗ | ✓ | ✗ |
| grant and remove roles, rename the project | | | ✓ | ✓ |
| archive and reopen the project | | | ✓ | ✗ |
| delete the project | | | ✓ | only when no owner with an open account is left |

- **One authorization function** answers "may this person read, contribute to or manage this
  project now?", from the database, on every request. The administrator role is not one of its
  inputs, so no code path can turn it into read access. Rights are never cached in tokens. When the
  answer is yes, it returns a **proof**, a value only it can build, bound to the database transaction
  that answered: what gives content or changes a project is a method of that proof, so an interface
  cannot forget to ask (it would not compile). The bytes of a meeting have one way out to a person,
  which asks, writes the audit event and returns them once the event is on disk. The operator's backup
  and export are apart (section 4).
- **The administrator role has its own proof**, which manages memberships, accounts and devices and
  gives no content.
- **An owner removes, and does not change, what someone else shared** (**decided on 2026-12-27**, Q12). The
  audit event names who removed it and whose entry it was, since the entry itself is gone. Who shared it
  keeps their own meeting, and an update of it does not put it back unseen: the app asks to replace only
  (`If-Match: *`), and the server answers `not_shared` (contract, Sharing).
- **Archiving and deleting a project** (**decided on 2026-12-27**, #112). Its owners archive it: read,
  searched and synced as before, with no new share, no update and nothing moved into it, until they reopen
  it. Withdrawing, removing and managing the members go on. Its owners delete it, at once: files, index,
  grants and subscriptions go, the audit log keeps the ids, and the fetched copies go at the next sync.
  Authors keep their originals, and the page says all of this before asking for a confirmation. An
  administrator deletes a project only when no owner with an open account is left, on an explicit action
  written to the audit log, without seeing any content.
  - Archived is checked in the transaction that writes, after the role. The members, their roles and the
    project's name still change. Archiving, reopening and deleting are the pages' only, never the app's.
    The page asks for the name; the route takes the id alone, and refuses a query or a body.
  - An administrator is refused (`has_owner`) while an owner has an open account, however long ago
    that owner last signed in. This is asked in the transaction that deletes, so an owner named meanwhile
    stops it. An administrator can first take the owners away, in so many words, or close their accounts,
    then delete: every step is in the log, and the threat model says it.
  - A deleted project has no page left, and the log holds no name. It keeps `project_deleted` (who, and
    whether as an administrator) and the earlier events of the project, with the ids of its meetings and
    of who shared them, for as long as the log is kept: the deletion writes no event per meeting.
- **A project keeps an owner whose account is open**, unless an administrator says explicitly that
  it may be left without one. Closing an account is never held back by this.
- **Anybody may leave** a project, whatever their role, the last owner excepted.
- **Members are shown** with their role, who gave it and when, and a mark when an administrator gave
  them a role at any time since they joined, themselves included. Changing the role later does not
  remove the mark.
- **A role given to a person may end by itself** (**accepted on 2026-12-27**, #128): an optional date, for
  somebody who joins for a known time. A reader's or a contributor's role may have one; an owner's takes
  none (`invalid_request`), so that a date never leaves a project without an owner, and making somebody an
  owner removes their date. A group's role takes none either: the directory says who is in it, and
  somebody who has both keeps the group's.
  - In the pages the day chosen is included: the browser sends the instant it ends where the person is, and
    writes the day back the same way. Today at the earliest, five years at most. The members whose role ends
    within 14 days come first, marked in words. Nobody receives a message (#103).
  - From that instant everything is as after a removal (G8), on every interface: before a transaction of
    the store does its work, the roles whose end has passed are removed, their subscriptions with them, and
    each writes one `role_ended` at the instant of its end. So no query has to know about dates, a database
    opened by hand reads as it is, and no background job is needed; the upkeep pass is one transaction
    among others. A role that cannot be removed (no room left for the event) refuses every request.
  - What follows: a copy of the database, or a reader that is not the server, may still hold a role whose
    end has passed until the next transaction; and a server whose clock is set far ahead removes roles for
    good.
  - A test lists the places of the store that may name the tables of roles, and refuses a new one.
- **Why a person reads a project** is shown (**accepted on 2026-12-27**, #129): the role they have and each
  thing that gives it, their own or that of a group they are in, by whom, when, until when, and whether an
  administrator stepped in. It shows names, roles, groups and dates, never a title or a text of a meeting,
  and only the groups an administrator chose, the only ones the server knows.
  - The reasons are the rows of the view the authorization takes the highest of (`project_role`), so they
    cannot say something else than what is decided. A closed account keeps its rows and opens nothing: it
    is said.
  - Where: « Pourquoi ? » on a line of a project's members, for its owners and for administrators, when a
    group gives that member a role (a role given by name alone is said whole on the line); « Projets
    lisibles » on « Personnes » of the administration; « Mon compte », for oneself. The last two say when the
    directory last said which groups the person is in: nothing newer is known. Where no group was chosen,
    they say nothing of groups.
  - One person's list stops at 500 projects, and says so.
  - Reading it writes no event, unlike everything one person did: an administrator reads nothing there that
    the members of each project do not already say.
- **The history of a project** is for its owners and for administrators: who was added, changed or
  removed, its renaming, archiving and reopening, each template an owner sent, and the meetings an owner removed, with who had shared
  them and never a title; by whom, as an owner or as an administrator, newest first. It is read from the
  audit log, which holds ids; names are put in when it is shown. An index of those actions alone serves
  it, so that a page does not take longer as the log grows with every file fetched.
- **The directory** is not public. Only who may manage a project can search it, for that project:
  three characters at least, against names and the part of the address before the `@` (the domain is
  in every address), twenty answers at most, open accounts only, 30 searches a minute and 200 a day
  per person. Only people who signed in at least once exist: there is no invitation (#133).
- **An administrator who wants to read a project must add themselves as a member.** That is a
  logged grant, visible to the project's owners in its member list and history. No approval is asked
  (**decided**, Q9).
- **To each their own entry** (**decided on 2026-12-26**, Q25): the share id is written in the file, so
  it proves nothing about who holds it. A shared meeting is an entry of the person who shared it, one
  per person and share id, updated and moved by them alone, or by a project owner once they have left
  (`not_yours` to anyone else); withdrawn by them, or removed by a project owner (above). Someone else
  who shares the same file makes an entry of their
  own: they block nobody, and the server says « shared by », never « author », since it knows who
  shared and not who recorded.
- **A move asks for a right in each of the two projects** (#43), in one transaction: to be who shared the meeting, or an
  owner of its project once they have left, and to contribute to the target. Whose the meeting is comes first, so that
  who may not move it learns nothing of the target; a target one may not read answers as one that does not exist. Each
  project gets an event, which does not name the other.
- **Removal**: a person removed from a project (directly, or by leaving a group) is refused on their
  next request, and the sync feed no longer lists the project's meetings, which tells the app to
  delete its copies. A computer that never reaches the server again, or that signed out before,
  keeps them. The documentation says this does not undo an export or a copy made before.
- **A person who leaves the company** has their account closed. Their shared meetings stay in the
  projects they were shared to (Q13). The project's owners take over their management: update,
  withdraw, move (D-028 of the app repository). As a last resort an administrator may force a withdrawal,
  which is logged and does not show them the content.
- **Erasing the name of somebody who left** (**decided on 2026-12-27**, #87, Q26). On an explicit action, an
  administrator has the name and address of a **closed** account replaced with « former member », everywhere
  the server writes them: pages, log, histories, `admin list`, exports; `shared_by` is `null` in the sync
  manifest and `sharer_left` stays `true`. Their roles, groups and subscriptions go, and the names of their
  computers. What stays is the id of the person and those of their devices, for the log and for the answer to
  a closed account. It cannot be undone, and the account cannot be reopened. The shared files do not change:
  a name written inside a meeting stays until the meeting is corrected or removed, and one in the template of a
  project until an owner sends another or the project is deleted, whoever wrote it. Each file also keeps its `sender`,
  a name written in the app, which may not be that of the person who shared it, and a project its name.
  Backups and exports made before still hold the name. One event, `person_erased`, by id.
  - **A closed account stays closed.** Issuer and subject are replaced by their HMAC-SHA-256 with
    `token.key`, under a label of its own, which backups hold with the database. Every sign-in computes it and
    looks for it in the same query as issuer and subject: one HMAC and one index lookup more.
  - **In the files of the database**, nothing of them is left: `secure_delete` zeroes what an update frees, and
    the write-ahead log is emptied after the erasure, or at the daily maintenance if somebody was reading it.
- **Withdrawing everything a person shared** (#87): an administrator, on a closed account only, erased or not.
  Every entry, in every project, archived ones included: rows and files at once, one `meeting_removed` per
  entry, which the project's owners see. The administrator sees how many meetings in how many projects, never
  a title (G6). The template of a project is not an entry: it stays, whoever sent it. The withdrawal is cut into transactions of 50, so that others get the store between two. If the server
  stops in the middle, what was not reached stays, each withdrawn entry is logged, and asking again finishes.
  Measured with 10,000 meetings while five others receive files, on a 14-core ARM laptop that was busy with
  other work (load about 25, macOS): 20 to 26 seconds, and another request waits 0.1 s typically, 0.4 s at most.
  With 200 per transaction it waited up to 3 s: the time goes into deleting the files.

## 7. Sharing and sync API

**Decided**: the contract of the API between the app and the server lives in the app repository,
since the client is built there: [§13 of `docs/contracts.md`](https://github.com/khairan-app/khairan/blob/main/docs/contracts.md#13-company-server). It is the only description
of the endpoints, the sign-in, the sync manifest, the errors, the versions and the limits on what the
app accepts. A change to the API is made there first. Every shared meeting belongs to a project of the
server (Q19): a meeting is never shared with named people only.

The contract case by case, request and whole answer, is in `fixtures/contract/` (#101): `tests/contract.rs`
plays each against the real service, and fails for a route of the app's door or an error code without
one. A change of these files is a change of the contract and goes with a pull request in the app
repository.

### What the server does for the contract to hold

**Identity and sign-in**

- `server_id` is made with the database and kept in it: an emptied or reinstalled server has another
  one.
- The sign-in endpoints are on the server's own origin, for the public client `khairan-app`, with any
  loopback port in the redirect address. A reused refresh token revokes the device.
- **A closed account** (provisioning or an administrator) is answered as such, with `server_id` and
  `person_id`, to every refresh token the server issued to that person, expired, rotated or revoked
  ones included. The server has to recognise a token long after it was issued, without keeping a trace
  of each one (a device gets a new one at every refresh). Proposal: a refresh token carries its device's
  id, signed by the server with a key kept beside the database. A token whose signature is right names
  its device, so its person, whatever became of it; the stored hash only says whether it may still be
  used. A `device` is then kept as long as its person. This answer is the only refusal that makes the
  app delete, so nothing else may produce it, a token that was not signed here least of all.
  The signature is HMAC-SHA-256. Only the hash of the one refresh token a device may use now is
  kept, so a signed token with another hash was used before, and revokes the device. The maximum
  lifetime runs **from the sign-in**: rotating does not extend it, or a person removed from the
  directory could stay signed in for ever. An access token is random and looked up by its hash.
- **An app whose refresh lost its answer signs in again.** Its next try presents a replaced token,
  which revokes the device. Accepting the replaced token once more, for a minute and while the new
  pair is unused, was considered and left out: a thief who presents a stolen token just after its
  owner refreshed, before the owner uses the new pair, would be given a pair instead of revoking the
  device there and then, and would keep it until the owner's next request.

**The routes of the sign-in** (`oauth.rs`), which ask for no token:

- `GET /oauth/authorize` accepts the client `khairan-app` and, as redirect address,
  `http://127.0.0.1:<port>/callback` and nothing else. Another client or address is never redirected
  to: the browser gets a page. Any other mistake, `state` over 1,024 characters included, goes back to
  the app as an OAuth error. No parameter may be given twice.
- The trip is kept under the provider's `state` and tied to the browser by a cookie
  (`__Host-khairan-sign-in`, `Secure`, `HttpOnly`, `SameSite=Lax`), of which the server keeps the
  SHA-256. `GET /oauth/callback` takes it only with that cookie; without it the trip stays where it
  is. A browser holds one such cookie, so of two sign-ins started side by side only the last comes
  back from the provider; two that came back one after the other can both be answered.
- Back from the provider, the app's trip goes to the page that asks the person
  (`GET /oauth/consent?request=…`), and their press (`POST /oauth/consent`) to the app (section 5).
- A sign-in that the provider or `access.allowed_groups` refuses, or whose identity token does not
  verify, goes back to the app as `access_denied`. A provider that fails (network, `5xx`, `408`,
  `429`, an answer that cannot be read) goes back as `temporarily_unavailable`: nobody was refused.
  No person and no device is recorded before the app has shown its verifier.
- The server's code lasts a minute and serves once; presented wrongly it is spent, presented again it
  revokes what it gave.
- The pages are plain HTML, in French or English by `Accept-Language`, with the company's name, and
  no script or outside resource. Only the one that asks the person has a style, a file of the server.

**What waits** is in memory, so a restart only means signing in again:

| | Bound |
|---|---|
| Unfinished sign-ins | 10 minutes; 2,048 for an address, 8,192 in all |
| Sign-ins waiting for the person's press | 5 minutes; 5 for a person, 1,024 in all |
| Codes | 1 minute; 5 for a person, 1,024 in all |
| Completed sign-ins, per person | 10 a minute, 100 a day (section 5) |
| Sign-ins started, per client address | 3,000 a minute |
| Codes and tokens this server never made, per client address | 20 a minute |

A client address is an IPv4 address or an IPv6 /64, the forwarded one only from `proxy_addresses`; a
refusal is `429` with `Retry-After`. The limits are sized for a whole office behind one gateway that
signs in on the same morning. The other limits, none of which counts an address, are in section 12.

**A right code or token is never refused because of what others presented**: 256 random bits and a
signature cannot be guessed, so the last limit is only there against the load. What is presented is
looked at first, and the count only chooses between `400` and `429` for what this server never made:
a token without its signature, an unknown code, a wrong verifier. A token or a code of its own that
ended, was replaced or was revoked is not a guess and is not counted. Refusing one writes nothing
and takes no write lock on the database (a few microseconds), except the one time a replaced token
revokes its device.

When all 8,192 places are taken, the oldest trip of the network (/24, /48) that holds the most goes,
so whoever floods from a few networks pushes out their own. Residual: a flood from many networks,
each holding less than an office does, pushes out that office's oldest sign-ins (about forty
networks against 200 under way, thousands against a single person).

A request that carries `X-Forwarded-For` from an address that is not in `proxy_addresses` is said
once in the log, without the address: behind an undeclared proxy, everyone is counted as one.

**Sync**

- The manifest carries `server_id` and `person_id`, and `id`, `shared_by` and `sharer_left` for each
  entry. `shared_by` comes from the signed-in person who shared it, never from the file. The same share
  id may be there several times, once per person.
- `min_interval_s`, and the `min_sync_interval_s` of the server's policy, are never under 1,800. A
  server cannot tell the sync button from the periodic fetch: it answers `429` with `Retry-After` to a
  device asking more than once a minute, and the app holds the longer interval.
- It never answers more than the contract's counts and sizes: 2,000 meetings in a project, and a
  subscription that would take a person past the manifest's limits is refused (`limit_reached`).
- Each file fetched is an audit event (G7); the manifest, which holds no meeting content, is not.
  Nor is a `304` or a `HEAD` on a file, which give none of it.
- A manifest is written from one transaction, whole or not at all: the app deletes the copies that it
  does not list. One that grew past the contract's limits (50,000 meetings, 500 projects) is answered `409
  limit_reached` (**decided on 2026-12-27**, Q27): the sync stops and deletes nothing, the person reads in the
  app that they have to unsubscribe from some projects, and the server's log names them.
- The minute between two manifests of a device is counted in memory: a restart forgets it, and
  nothing is written for it.

**After a meeting was shared** (**decided on 2026-12-27**, #107)

- On its author's computer, the meeting may be changed, moved to another project, deleted or made
  confidential. The app then **offers** to update, move or withdraw what was shared. It never does it
  by itself, not even for a meeting made confidential: that one is no longer updated, and what was shared
  before stays readable until the person withdraws it. The app says so.
- The server has no part in it: it cannot tell that a meeting changed on a computer.

**Transcripts forbidden after the fact** (**decided on 2026-12-27**, Q14, to build)

- When the operator forbids transcripts, the server **takes them out of the meetings already shared** and
  keeps the rest: summary, decisions, actions. With the sentences go the notes and the chapters, which the
  format allows only with them. The files are written again, the index too, and the former ones deleted.
- Such an entry has another `etag` and the same `exported_at`: the app takes it at the next sync, which
  removes the transcript from the copies fetched. Its author's own meeting is not touched, and a later
  update by them is taken as before.
- Allowing transcripts again brings nothing back: who shared a meeting shares it again. A backup made
  before still holds the transcripts, and restoring it takes them out again before anything is served.
- No transcript is served from the moment the server starts with the rule, whether its file was written
  again yet or not. An event says for each project how many meetings were changed.

**Requests**

- One layer over all the routes asks for the access token: nothing under `/api/v1` but `/server` is
  answered without one, a path that does not exist included. Two `Authorization` headers name nobody.
- A file is sent a piece at a time, so many slow downloads cannot fill the memory. Its audit event is
  on disk before the first byte leaves.
- `can_create_projects` in `GET /api/v1/me`, and the refusal of `POST /api/v1/projects`, follow
  `access.project_creators` (section 6).

**Projects and meetings**

- **The move** (`POST /api/v1/meetings/{entry}/move`, built, #43) keeps the entry, its file and who shared it. It
  applies the checks of the target project: role, archived or not, 2,000 meetings, title. The company may have excluded a
  word of the title since the meeting was shared: the server reads it again in the stored file, which is no read by
  anybody and has no event. Leaving an archived project is allowed, entering one is not. A meeting that is in the target
  already answers `204`: nothing is checked, nothing changes and **no event is written**.
- **No limit of its own on the move.** No bytes are sent and little is read, but each move writes two events, and one for
  each link it makes (at most 100). Somebody
  who contributes to two projects can move a meeting of theirs back and forth in a loop, and make the log grow as fast
  as the server answers. The log says who it is each time. A project that is full, in meetings or in size, takes none.
- **Provisional: a move to a project that has no room** under the company's limit answers `409 storage_full` with
  `"limit": "project"`. The contract does not list that code for this route yet, and the maintainer has not confirmed
  it. One call in the store decides it (`Proof::project_has_room`, in `moving.rs`), with its test
  (`a_full_project_takes_no_meeting_from_another`).
- Once a person's account is closed, a project owner may update, withdraw and move what they shared;
  `shared_by` does not change.
- The template of a project (`GET /api/v1/projects/{id}/file`, built, #43) is a project file with no meeting: the
  server writes it from the last project file an owner shared, `exported_at` and `sender` included, and always says that
  it holds no transcript. Its `etag` is the `template_etag` of the manifest. Who has it already, or asks with `HEAD`,
  reads nothing and makes no event. `404` when no owner sent one.
- **The template is the owners'** (#105). It holds the project's base context, which the app gives to the AI of
  everybody who subscribes: instructions, unlike the text of a meeting. A contributor's project file shares its
  meetings and leaves the template as it is, and the answer says so. The role that counts is that of the transaction
  that writes. A template is an event of the project each time an owner sends one, even the same. The last one sent is
  kept, whatever date its file has: the contract orders the versions of a meeting, not those of a template. Test:
  `contributor_cannot_replace_template`.
- The team settings are sent in a format no higher than the app asks for (section 8).

### Upload checks

Every uploaded file is untrusted input. The server reads it with the **same rules and limits as the
app**, using the app's MIT reading code (section 12), and adds:

- G1: the archive holds exactly `manifest.json`, `project.json` for a project file, and the
  `meetings/<share_id>.json` entries the manifest lists; anything else refuses the whole file (built, below);
- password-protected files are refused (`protected_file`): they cannot be checked or indexed, and
  TLS already protects them in transit (Q16);
- G3: a project file whose template is confidential is refused (`confidential`), and a meeting whose
  title holds an excluded word of the applicable team settings (`excluded_title`);
- G4: `segments`, `notes`, `chapters` or `speakers` without `manifest.transcript`, or a transcript when
  transcripts are forbidden, refuse the file (`transcript_forbidden` for the latter);
- the meeting share id in the path matches the file, and the person may share into the project of the
  path;
- `exported_at` is not more than 5 minutes after the server's clock (`clock_ahead`, #110), and that is the answer
  however far ahead it is. It comes from
  the computer: kept, a date a year ahead would make every later correction `outdated`. The server
  orders the versions of one entry with it, and nothing else: "shared on" and "updated on" come from
  its own `uploaded at`.

A refused file is not stored, not even in part, and the error says which rule refused it.

**Built for a meeting** (#43): `PUT /api/v1/projects/{id}/meetings/{share_id}` and `PUT /api/v1/meetings/{entry}/file`
apply all of this list, in this order.

1. **The rights, before a byte of the file is read**: the role in the project, which answers `404` to who may not see
   it, whether it is archived, whose entry it is, and whether there is one when only a replacement is asked for. They
   are asked again in the transaction that writes, so who is removed while sending shares nothing.
2. **What it may cost** (section 12): its size, the uploads of the person, the memory and the time.
3. **The file**, in `khairan_file::check_meeting`: read with G1, G3 and G4; it is a meeting file, of the meeting the
   request names; its `exported_at` is at most 5 minutes after the server's clock; it is **written again** from what was
   read, and what was written is read again with the same rules. Nothing else makes what the store takes
   (`CheckedMeeting`): `clippy.toml` refuses its constructor elsewhere, and the one that tests use is behind a feature
   of the store that only tests turn on.
4. **The store**: one transaction asks for the rights, compares the versions, counts what is held, writes the file and
   the audit event. Nothing touches the disk before, not even a temporary file.

**Built for a whole project** (#43): `PUT /api/v1/projects/{id}/file` goes through the same four steps, and is taken
whole or refused whole.

- **Each meeting goes through what a meeting goes through.** `khairan_file::check_project` has the app's reader say that
  the file is valid as a whole, without keeping what it reads. Then it makes, of each meeting, the file that would have
  been sent for it alone, and gives it to `check_meeting`. So there is one way in, one meeting at a time in memory, and
  the same bytes: the same content is `unchanged` from one route to the other
  (`a_meeting_is_unchanged_from_one_route_to_the_other`). The template goes the same way, as a project file without a
  meeting.
- **One meeting at fault refuses the file**, by whichever rule. A clock that is ahead is said last, when nothing else is
  wrong. Nothing of a refused file stays: no meeting, no template, no file on the disk, no event.
- **The store asks twice** (section 4): a first transaction refuses what can be before the disk is touched, the files are
  written, and a second transaction asks everything again. What changed in between counts.
- An event for each meeting, as if they had been shared one by one, and one for the template.
- A project without a meeting is valid, and brings its template. From a contributor, whose template is left aside, it
  changes nothing and **no event is written**: the answer is `200`, with `"template": "kept"` and no meeting.

`shared_by` is the person of the token: the file's `sender` is free text and decides nothing. `If-Match: *` asks for a
replacement only, and any other value is refused (`400`) rather than taken for a plain share. That is for a meeting. **On
a project, `If-Match` is not read**: the contract gives a project file no such check. A meeting that an owner had removed
comes back with it, answered `created`, and the app says so.

| What is refused | Answer | `rule` in the log and the metrics |
|---|---|---|
| Over the limit, as sent or once written again | `413 too_large` | `too_large` |
| Of a later version of the format | `422 unsupported_format` | `newer_format` |
| Protected by a password | `422 protected_file` | `protected` |
| Something else than the expected entries (G1) | `422 invalid_file` | `unexpected_content` |
| A confidential template (G3), whatever route the file is sent to | `422 confidential` | `confidential` |
| An excluded title (G3) | `422 excluded_title` | `excluded_title` |
| A transcript that was not ticked (G4) | `422 invalid_file` | `transcript_not_ticked` |
| A transcript when they are forbidden (G4) | `422 transcript_forbidden` | `transcript_forbidden` |
| A project file, or another meeting than the one named, where a meeting is shared | `422 invalid_file` | `another_meeting` |
| A meeting file where a project is shared | `422 invalid_file` | `not_a_project` |
| Dated more than 5 minutes ahead, by minutes or by years | `422 clock_ahead` | `clock_ahead` |
| Anything else that is not a valid file | `422 invalid_file` | `invalid` |
| By the store: `forbidden`, `not_found`, `not_yours`, `not_shared`, `archived`, `conflict`, `outdated`, `limit_reached`, `storage_full` | its own | the same word |

**Decided on 2027-01-02** (#43):

- **The server keeps the file written again from what it read, not the bytes received.** The `etag`, the size that
  counts and `unchanged` are those of the written file. The same content gives the same bytes at each sending and after
  a restart: the archive holds no date of its own. Those bytes come from the versions of `zip`, of its compressor and of
  `khairan-format` in `Cargo.lock`. A release that changes them leaves what is stored as it is: a meeting sent again
  unchanged is then `outdated` and no longer `unchanged`, and a real update is taken as before. A test holds the bytes
  of one file, so that the change is seen when it is made.
- **The fields of a newer app are lost until the server is updated.** What the server does not know, it does not write:
  the other computers do not get it, and it comes back only when the meeting is shared again after the update.
- **A clock that is days ahead is a clock that is ahead.** The app's reader takes a file dated more than 24 hours ahead
  for one that is not valid. The server then looks at it again with its own date in the place of the file's, and of the
  checks of actions after it: if it could be taken, the answer is `clock_ahead`; if not, the file keeps the refusal it
  had. Nothing of that second look is stored.
- **`invalid_file`** is the answer for something else than the expected entries, and for a transcript that was not
  ticked. The contract has no code for them and does not change; the log and the metrics tell them apart.
- **`unsupported_format`** is the answer for a file of a later version of the format, also when it holds another kind of
  entry. G1 is not weaker for it: such a file is refused as the other, before anything is decompressed but its manifest,
  and nothing of it is kept.

**How G1 is checked** (#39), in `khairan_file::read`, which is the only way the server reads a file (`clippy.toml`
refuses the app's reader, and what opens an archive, elsewhere):

- **Before anything is decompressed**, the archive is opened by the code the app's reader opens it with (`zip`, one
  version in `Cargo.lock`), and every byte must be where the app's writer puts one: the entries one after the other
  from the first byte, the directory, the end record, and nothing else. So are refused bytes before, between or after
  the entries, a comment, an extra field, a name given twice, a header that does not say what the directory says,
  entries that share their bytes, and any name but the three expected forms, compared byte by byte.
- **Once the reader is done**, since only the manifest says it, the entries must be those it lists: a `project.json` in a
  meeting file or a meeting that is not listed refuses the file. Neither is decompressed, so such a file costs what a
  valid one does. An entry that is listed and missing is refused by the reader.
- The refusal is its own (`Refused::Unexpected`) and quotes nothing of the file. Before it is given, the manifest alone,
  copied into an archive of its own, is shown to the app's reader: one that says a later version of the format gets the
  answer of a newer Khairan.
- The app writes this layout with each `zip` of its published versions (9.8.2, 9.9.0, 9.10.0: the pinned commit has the
  last, the server 9.10.1). **An app that wrote another would have all its files refused** until the server takes it, and
  little warns of it. Most tests read what `khairan_format::write` gives, but built with the server's `zip`, not the
  app's: they see a change in the app's code, not one in its `zip`. For that, one test reads a file written in the app's
  repository with its own `Cargo.lock`, and another fails when `rev` (section 12) is raised to a commit with another
  `zip`, until that file is written again. Neither sees an app released after the pinned commit, nor one built on
  Windows or Linux: the file was written on a Mac.

**How G3 and G4 are checked** (#42), in the same `khairan_file::read`. It asks for the `UploadRules`, which are made from what
the server loaded at start (`http::Info`) and from nothing else: a route can neither leave them out nor write its own.
Each rule has its own refusal, for the whole file: one meeting of a project file refuses all of it, and nothing of it is
given back. A refusal is a name alone: no title, no excluded word, no text.

- **Titles are compared as the app compares them**: without case or accents, composed or not, `œ` as `oe`, `æ` as `ae`,
  punctuation as a space, but a dash or an underscore inside a word. A word is found inside another (`RH` in `Marhaba`),
  and one with no letter and no digit excludes nothing. The rule is a copy of the app's (`from_app.rs`; the originals
  are `title_excluded` in `settings/mod.rs` and `normalize` in `text.rs`, of `crates/khairan-core/src`), with the same
  version of its Unicode tables. A test compares both, whole, with the pinned commit (section 12).
  `tests/excluded-titles.json` holds what the app's code answered to 87 cases. Residual: letters and lower case come
  from the standard library of the compiler each is built with.
- The app keeps the first 500 words of at most 100 characters and drops the others. The server uses them all, so it may
  refuse a title that the app lets through, never the reverse for the words of this file. Words that a person added on
  their own computer are not known here.
- A meeting without a title is sent by the app under « Réunion » or « Meeting », which is compared as any title. A word
  found in it (`union`) refuses such a meeting, which the app does not hold for confidential.
- A key that is not known is ignored, as in the app: `excluded_title` excludes nothing. The server says at start, and
  `check-config` says, how many words are in effect, zero included.
- **What comes from the transcript** is the sentences, the notes, the chapters and the names of the speakers. The app
  sends none of it when the transcript is not ticked; it never writes `speakers` at all. Chapters without sentences are
  refused by the reader already. A field that the format gains does not compile until it is put on one side.
- Decisions, actions, the evidence of an action's check and the note of a link are taken without the transcript: the app
  sends them with the summary. They may quote what was said, and nothing tells it from the rest.
- When transcripts are forbidden, a file that says it has one is refused even if it holds none, and one that holds some
  without saying so gets that same refusal.
- **What the titles cost**: each excluded word is prepared once, when the server starts, and a title is looked up among
  them sorted. The largest project (2,000 meetings) with the longest titles (500 characters, each made of three letters),
  in a release build on an Apple M4 Max: 11 ms to read without excluded words; 0.7 s with 500 words of 100 characters,
  0.45 s with 110,000 short ones (1 MB), and 1.15 s with the worst found, 1 MB of words that start as the titles do.

**What can still hide**, in a file that is kept:

- **sound written as text** in a field the reader knows, a summary for instance. Nothing tells it from text. Tens of
  megabytes fit;
- a date is kept as it was written, so a long fraction of a second holds digits that whoever forged it chose.

**What a forged file hides elsewhere is not kept**, since the file is written again. It is not refused either, and the
server does not say that it was there: what follows the end of an entry's compressed data; a field that the reader does
not know; a field of `manifest.json` given twice, of which the reader keeps the last; what the reader corrects or leaves
out (the `kind` of a note without text, a tag that is too long); the unused bytes of each entry's header, and the way
its content is compressed or spelled. Test: `what_hides_in_a_file_is_not_kept_and_the_same_content_is_unchanged`.

**The route of a project is stricter on one point**: a field of `manifest.json` given twice refuses the file
(`invalid_file`), where the route of a meeting keeps the last. The server reads that manifest itself, to make the files of
the meetings, and takes no field twice. The second look at a file whose clock is ahead does the same. Nobody but who forges
a file sees it. Test: `a_manifest_field_given_twice_is_refused_for_a_project`.

**Fuzzed** (#49): `fuzz/` holds four targets for `cargo-fuzz`, a workspace of its own since they need a nightly compiler.
They give files to `read`, `check_meeting` and `check_project`, for four companies: with transcripts or without, with
excluded titles or without.

| Target | What the fuzzer makes | What it reaches |
|---|---|---|
| `file` | The bytes of the file, from files that the tests make | The opening of the archive, and what comes before |
| `archive` | The way an archive is put together around a content that is right: bytes hidden in each place, names, headers, entries given twice, taken out or not compressed, false sizes, an entry of 300 MB | G1, and the bound on what is decompressed |
| `text` | The text of each entry, in an archive that is right | The reading of the manifest, of the template and of the meetings |
| `content` | A valid content, and what is wrong with it, or nothing | G3, G4, the clock and the request: the answer is known, and must be that one |

- **What must be true of a file that is taken** is in `fuzz/src/checks.rs`, which reads it without the server's code: no
  entry but the listed ones and no byte outside them, no field that the format does not have (a sound, an aside), no
  confidential template, no excluded title, no transcript that is not ticked or is forbidden, no date ahead, a size within
  the limit. Sent again, it is taken again, and is the same. What is kept is what was read, and what the store is told
  beside the file (its dates, whether it holds a transcript) is what the file says. Two things may still move at one more
  reading, in files that the app does not write, and the targets let no other pass: a tag that kept a `#` too many loses
  it (`# #x`, then `#x`, then `x`), and the last digit of a number written with more digits than a time has.
  The same bytes sent twice always give the same file. Only the file that the server wrote, sent back, may then be an
  update, or `outdated`, instead of `unchanged`.
- **Time and memory**: a target stops at a file that takes more than 20 s, asks for more than 300 MB at once or makes it
  hold more than 2 GB. Its files are small: what large ones cost is measured apart (section 12).
- **Versions**: the targets are built with the server's `Cargo.lock`, which `scripts/fuzz.sh` completes with the two crates
  of `fuzz/added.lock`. Two things are written twice, and raised in `fuzz/Cargo.toml` with the server's: the `rev` of
  `khairan-format`, and the major version of a crate that both name (`zip`, `serde_json`). The script stops and says so when
  they differ. A crate of `fuzz/added.lock` that the server comes to need is taken out of it, and the nightly compiler of
  `fuzz/rust-toolchain.toml` is never older than `rust-version`.
- **When**: a minute each on a pull request that changes what reads an upload (the job `fuzz` of `ci.yml`), and 45 minutes
  each every Wednesday (`fuzz.yml`). It is a search, not a proof: nothing found says only that.
- **When a target stops**, the run is red and GitHub writes to the maintainer. The log, which is public, says which
  target and nothing else, for a file it starts from as for one it makes, and the file stays on the machine, which is
  deleted: it may show a flaw of servers in service. To find it again, run `sh scripts/fuzz.sh 2700 <target>` on the
  same commit. The search is random: it may take longer, or less. A leak of memory is looked for on Linux only. The file
  is then in `fuzz/artifacts/<target>/`, and `sh scripts/fuzz.sh replay <target> <file>` plays it alone, with the same
  bounds of time and memory. Until it is known to be harmless, or is corrected, it is a vulnerability:
  [`SECURITY.md`](../SECURITY.md) says where to speak of it, which is not an issue nor a pull request. What is corrected
  gets an ordinary test, which makes its file by code.

### Same meeting recorded by several people

**Decided on 2026-12-27** (Q11):

- When a meeting is shared, the server looks in the same project for the other shared meetings, those of
  the same person included (two computers may have recorded it, #111), whose span overlaps it, with the
  app's merge-candidate rule (start to end, overlap measured in whole seconds). When they overlap by **at
  least half of the shorter one** they are linked; below it they are only suggested to those who shared them.
- Two entries of one project with the **same share id** are the same file, or two versions of it: they
  are always linked, and that link cannot be undone. Nothing is stored for it.
- A link never changes either file. Both are in each other's `same_as`, in the answer to a share and in the sync, for
  who reads the project; what the app does with them is the app repository's.
- Any of those who shared them can undo any other link, and the server does not make it again. Links are
  audit events.

**Decided on 2027-01-02** (#47):

- A suggestion has two buttons, « C'est la même réunion » and « Ce n'est pas la même ». One of those who shared the two
  is enough, for everybody.
- A link that was undone can be made again **by hand**, by one of them, never by the server.
- An update that brings a link of the server under half turns it back into a suggestion, when some overlap is left, and
  the log says so. A link made by hand and one that was undone do not move.
- A withdrawal erases everything: a meeting shared again is a new entry, and the server remembers nothing that was said
  of the one before.
- When somebody left the project or their account is closed, only the others who shared decide. The project's owner
  decides nothing for them.
- **A move** leaves the links in the project the meeting came from, and the server compares again in the one it enters.
  What was undone stays undone, should the two meet again.
- **An archived project** lets go of links and takes none.
- **100 links at most** for a meeting, those of the same share id included, the longest overlaps first. A meeting that
  has as many takes no more, by hand neither, until one is undone.
- **A meeting that lasted no whole second** is neither linked nor suggested. That of a file without an end is over with
  its last sentence, as in the app, so one sent without its transcript has no length.
- **What was on the server before the update** is not linked by it: two that overlap are suggested, and compared at the
  next share of one of them, the same file again included.

**Built** (#47). The server compares on a share, an update, a whole project and a move, in the transaction that writes.
Links go by pairs: A with B and B with C say nothing of A and C, so a wrong link stays alone. `same_meeting` holds one row
for two entries: a link of the server, one somebody made, or one somebody undid. A suggestion is no row: it is found
when the page asks. The page of each meeting under « Mon compte », « Ce que vous avez partagé », shows the links, the
suggestions and what was undone, with who shared each and when it took place, never a title, and the buttons: this is not
in the contract with the app. Who did not share a meeting gets there the answer of one that does not exist, and two that did
not take place at the same time answer as if the other did not exist either. To link two meetings or undo their link, who
reads the project and shared neither is refused with `403`: they see both in the sync already.

Technical bounds, within the 100 above, so that nobody's made-up meetings cost the others much or take their links:

- **20 links of the server for a meeting, the longest overlaps first, 5 of them with the meetings of one person.** More that
  overlap stay suggested.
- **20 links in all with the meetings of one person**, made by hand included.
- **No share, withdrawal or move undoes a link between the meetings of two others.** A copy of a file is never refused, and
  nothing is undone to make room for it: past 100, `same_as` leaves out copies and keeps every link, so a copy may name a
  meeting that does not name it.

Accepted: four people together can take the 20 places of a meeting before it is linked to a fifth person's, which is then
only suggested, and five can take the 100. Who shared the meeting undoes one of theirs to link another.

A backup and an export take the links of a meeting with the version they copy, and none of the server's that does not hold
for the two versions they have. Of meetings that change while it is made, a backup may lack a link that holds: once
restored the two are suggested, and linked at the next share of one of them. The code is in `same_meeting.rs`, and
the tests are in the file of that name:

| Rule | Test |
|---|---|
| Half of the shorter one, in whole seconds | `half_of_the_shorter_one_is_enough_and_less_is_not`, `the_overlap_is_in_whole_seconds_as_in_the_app`, `two_recordings_that_overlap_by_half_of_the_shorter_one_are_linked`, `recordings_that_overlap_are_said_to_be_the_same_meeting` |
| Suggested below half, to who shared them only | `below_half_they_are_only_suggested_to_who_shared_them`, `a_suggestion_is_answered_by_one_of_those_who_shared_them`, `who_shared_one_of_two_meetings_says_whether_they_are_the_same` |
| Undone, and made again by hand only | `what_one_of_them_undoes_the_server_does_not_link_again` |
| Nobody else decides, nor learns of a meeting they cannot read | `nobody_else_says_what_two_meetings_are`, `nobody_else_sees_or_says_what_two_meetings_are`, `an_entry_of_another_project_is_never_linked_nor_said`, `the_log_says_links_to_who_reads_the_project_only` |
| An update, a withdrawal, a move | `an_update_that_changes_the_time_changes_the_links_the_server_made`, `a_withdrawn_entry_leaves_no_link_and_nothing_is_remembered_of_it`, `a_moved_entry_leaves_its_links_and_finds_those_of_where_it_goes`, `a_link_made_by_hand_does_not_follow_a_meeting_that_moves` |
| A project archived or deleted, somebody gone | `an_archived_project_undoes_links_and_takes_none`, `a_deleted_project_leaves_no_link`, `who_left_keeps_their_links_until_their_meetings_go` |
| 20 by the server, 100 in all, and no length | `the_server_links_twenty_at_most_and_five_of_one_person_the_longest_overlaps_first`, `an_entry_has_a_hundred_links_at_most_and_twenty_of_one_person`, `twenty_of_one_person_by_hand_is_the_most`, `a_meeting_that_lasted_no_time_is_neither_linked_nor_suggested` |
| Nobody undoes the links of others, nor fills the log | `nobody_makes_others_lose_a_link_between_their_meetings`, `a_project_sent_again_and_again_to_fill_the_log_is_stopped`, `a_meeting_moved_back_and_forth_is_stopped` |
| A backup and an export, and what an earlier version held | `a_backup_brings_back_the_links_and_what_was_undone`, `the_links_of_a_meeting_updated_meanwhile_are_those_of_the_version_copied`, `a_link_that_does_not_hold_for_the_versions_copied_is_not_in_the_copy`, `a_meeting_updated_meanwhile_names_those_it_is_now_linked_to`, `what_an_earlier_version_held_is_suggested_then_linked_at_the_next_share`, `the_same_file_again_after_the_update_says_how_long_the_meeting_lasted` |

## 8. Team settings

**Decided**: the server hands out team settings, which can only narrow, as a settings import does
today.

The settings are in the app's existing, stable team settings format (TOML, `steno_format = 1`): **one file, the same
for the whole company** (**decided on 2026-12-27**, Q24), none for a project in the first version. The configuration
names it; the pages show it to administrators and do not change it (#74). `GET /api/v1/team-settings` returns it (contract), and
the app applies it as a settings import. The server adds no key to that format until the contract defines the table
it reserves, `[company_ai]`; its own policies (transcripts allowed, sync interval) come from `GET /api/v1/server`.
Its excluded titles are also used by the upload check (G3).

**How long computers keep things is not the server's** (**decided on 2026-12-27**, #91). Retention can only get
shorter in a settings import, but shortening it deletes: a wrong value, or a stolen administrator's session,
would erase transcripts on every connected computer, those of meetings never shared included. So the app
ignores the retention of the settings and of the project templates that come from a server (contract), and the
server leaves `privacy.transcript_retention_days` and `privacy.audio_retention_days` out of what it hands out,
and says it to whoever gives it a file that holds them. A person who imports a settings file by hand keeps
today's rule.

**Built** (#41): `policy.team_settings_file` names the file, read by `serve` and `check-config` only. The server
refuses to start on one that anybody can write to, that is not UTF-8 TOML of 1 MB at most, has another
`steno_format` than 1, holds `[company_ai]`, or whose `privacy.excluded_titles` is not a list of texts (#42): passed
over, it would let every title in, and the app refuses such a file whole. It does not copy the app's check of each
other setting. It hands out the file written again from what it read, so without comments, the same bytes at every
start, to anyone signed in and with no event for a reading. Its SHA-256 is the `ETag` and the manifest's
`team_settings_etag`. A file added, removed or changed is a `policy_changed` event at the next start. The check of
titles (G3) is applied to every file that is received (section 7).

## 9. Audit log

**Decided**: the server keeps a log of who read or shared what.

**Proposal**:

- Events: sign-in and sign-out, device created or revoked; meeting shared, updated, withdrawn, taken over by an owner; meeting moved, one event in each project (`meeting_moved_out`, `meeting_moved_in`), neither of which names the other; template sent by an owner (`template_taken`) or given to an app (`template_fetched`); account closed or opened again, name erased; data restored from a backup;
  file fetched by the app; everything exported by the operator; meeting opened in the web view; MCP tool call returning content; AI
  question and the meetings it used; project archived, reopened or deleted; meeting removed by an owner
  (with who had shared it); role granted or removed;
  role gained or lost through a group; a role given an end, that end changed or removed, and the role ended
  (`role_end_changed`, `role_ended`: the end is a field of the event);
  policy and team settings changed;
  link between two meetings made by the server or by a person (`meeting_linked`, `meeting_linked_by_hand`), no longer
  holding after an update (`meeting_link_ended`), or undone by a person (`meeting_unlinked`): each names both meetings, by
  their ids and who shared them, to who reads the project and to the administrators; administrator actions.
- A project renamed is an event too. A browser's sign-in and sign-out name the session, not a device.
- A rule the operator changed in the configuration is an event when the server next starts
  (`policy_changed`): transcripts allowed, the shortest time between syncs, who creates projects,
  retention, the length of a sign-in, the size of a file, who may sign in (`access.allowed_groups`)
  and which group administers (`access.admin_group`), and the team settings handed out (section 8). It says the
  rule, what it was and what it is,
  in numbers and words of a closed list, never the name of a group: a digest kept beside the rules,
  not in the log, tells that a list or a group is another one. It is about the rule, not about who
  gains or loses the role, which the next sign-in or directory answer writes. The log says what the server
  ran with, not what the file said meanwhile: a change undone before a start leaves nothing, and a
  restored server says what differs from the backup's rules. The first start writes none.
- Each event holds the time, the person, the device or session, the interface, the action, and
  **ids only** (project, share id), never titles or text, so that administrators can read the log
  without reading content.
- Append-only: the server has no code path that edits or deletes events, except the retention set
  by the operator. A hash chain over events (each event holds the hash of the previous one) makes
  later tampering visible.
- **Decided** (Q15): readable by administrators, and by project owners for their project; **no IP
  address** in it; kept **one year** by default, a length the operator can change.
- **Each person sees their own part** (**decided on 2026-12-27**, #117), under « Mon compte », each part read
  when it is opened:
  - **what the log says of them**: the events they did and those about them, the most recent first, an
    event once when both are them. That an administrator asked for everything they did
    (`person_looked_up`) is one of them, and says who asked. They download the same as JSON lines,
    without `prev` nor `hash`, which say nothing without the lines between;
  - **who received what they shared**: their meetings that are on the server, by project, and for each
    one what the log says of it: who received it, when and through what. By name, since the owners of
    the project already read it so, **without a count, and nothing about who did not receive it** (#125).
    It stays theirs once they left the project or withdrew the meeting, which their log then leads to.
    Who may ask is the sharer the meeting names, or, once it is gone, the one the log says shared or
    lost it; anybody else gets the answer of a meeting that does not exist. A withdrawn meeting whose
    events retention deleted is nobody's any more.

  Reading or downloading one's own part writes no event.
- **What it is for** (**decided on 2026-12-27**, #125): security, and answering « who read this ». It is not a
  way to follow what employees do: nothing in the server adds up, ranks or compares people.
  **Proposal** for its page (#75): it starts from a project, a meeting or a security event. Asking for
  everything one person read stays possible, since a compromised account needs it, and is itself an
  event. An export can be turned into a report outside the server: the documentation for the company
  (#99) says so, and that this is its responsibility.
- **The chain.** Events are numbered. Each hash covers the previous one and every field of the event,
  each with its place, type and length. The server keeps the number and hash of the last event, and
  of the last one retention deleted, where the chain now starts; deleting writes an event that says up
  to which number. Verification names the first event that does not fit, and retention deletes
  nothing from a chain that does not hold.
- **What the chain cannot show**: someone with root on the host, or with write access to the database,
  can recompute every hash and the kept ends, or put an older copy of the database back. Only a copy
  of the log held elsewhere shows that.
- **A role that comes from a group leaves a trace in the project it opens** (#90). When a sign-in or
  provisioning adds a person to a group that holds a role, each project concerned gets an event: the
  person, the role, the group and where the change came from. Its owners see it as they see a
  membership an administrator granted themselves. A person who already had as high a role there makes no
  event.
- **A role given to a group is one event** (`group_role_granted`, `_changed`, `_removed`), however many
  are in it: the members of the project show who is. So the log holds, for a group, when it was given what,
  and for a person, when they joined or left a group that held a role (`role_gained_by_group`,
  `_changed_`, `_lost_`, with `sign_in` or `directory`). It does not list who was in a group at the moment
  it was given a role. Who gives a group a role that lets themselves in gets an event of their own, an
  administrator first of all.
- **Cost**, measured with 5,000 people in one group on a laptop (release build, `fsync` of macOS): giving
  or taking the role 6 to 9 ms, listing the project's members 11 ms, the administration's list of people
  6 ms. One event per person would have added about half a second to each, and 5,000 events an owner can
  write again at will.
- Exportable as JSON lines, so that a company can send it to its own log system.

**What the company is told, and its employees** (#99). [`data-protection.md`](data-protection.md)
says what personal data is kept, who reads it, for how long and how it is erased, for whoever answers
for it. The pages show each person a short notice, at their first sign-in in a browser until they say
they read it, and under their account. It informs: nothing is ticked and nothing is agreed to. It is
kept per person (`person.notice_read_at`), not per browser. A change to what the server keeps or shows
changes both.

### The log in the pages

`/web/api` only: the app's door has no route to the log (`journal.rs` in the store and beside the
routes).

| Route | Who | What |
|---|---|---|
| `GET /web/api/admin/log` | administrator | the log; `from`, `until`, `kind`, `project`, `meeting`, `before` |
| `GET /web/api/projects/{id}/log` | owner, or administrator | what it says about one project; `from`, `until`, `kind`, `meeting`, `before` |
| `POST /web/api/admin/log/person` | administrator | everything one person did, each page asked written as `person_looked_up` |
| `GET`, `POST /web/api/admin/log/verification` | administrator | the last verification of the chain; verify now |
| `POST /web/api/admin/log/export` | administrator | the lines `audit export` writes, whole or for a period, written as `audit_exported` |
| `GET /web/api/me/log` | oneself | what the log says of the session's person; `before` |
| `GET /web/api/me/log/export` | oneself | the same, whole, as JSON lines |
| `GET /web/api/me/meetings` | oneself | the meetings they shared that are on the server; `before` |
| `GET /web/api/me/meetings/{id}/log` | who shared it | what the log says of one of them; `before` |

- A page is fifty events, the most recent first. `from` and `until` are milliseconds since 1970, the
  second excluded: the browser says where a day of its time zone begins and ends. `before` is what
  the page before gave: a time and a number, so that events deleted by retention meanwhile make the
  next page neither fail nor skip.
- The kinds are `sign_ins` (and devices), `projects` (and roles), `sharing`, `reading`,
  `administration` and `log`. Each action has one, in the same list that gives it its name.
- **Names, never titles.** An event holds ids; the names of people and projects are read when the
  page is. A meeting is its entry's id, and who shared it as the log says it. To an administrator who
  is not a member, that id opens nothing: there is no route that gives a meeting for this role.
- An owner is not told the computers an event names, nor is a person in their own part.
- **In one's own part, a name is what the person may read now**: a project they are no member of, and a
  group that gives no role in a project of theirs, show as the start of their id, so that a later new
  name is not told to them. People are named. A meeting has no title anywhere.
- **One's own download** is a `GET`, since it changes nothing and writes nothing, started by a form so
  that the browser writes the file. Another site's page starts none (`Sec-Fetch-Site`). One runs for a
  person and four at once, apart from the administrator's two, so that no one person keeps the log from
  being downloaded. It is read like the administrator's, the most recent event first, cut if retention
  deletes events meanwhile or after an hour, and refused to a browser with a `303` to
  `/account?download=…`. A file is whole when the HTTP answer came to its end. It is cut
  once the session that asked ends or the account is closed.
- **Nothing counts or ranks people** (#125): no total per person, no sorting by person, no list of
  people by what they did.
- **Verification**: one at a time for the whole server, the daily one included. Who asks while one
  runs waits for it and gets its answer.
- **A download** is started by a form, so that the browser writes it to a file as it comes and
  neither the server nor the page holds it. A form sets no header: the CSRF token is one of its
  fields, and since the pages send no referrer, which makes a browser say `Origin: null`,
  `Sec-Fetch-Site: same-origin` is what says where it comes from. A link cannot start one.
  The log is read a thousand events at a time on the read-only connection, with nothing held between
  two pieces. It is cut, without the last chunk of its HTTP answer, if retention passes what was not
  sent, after an hour, or when the client takes nothing for thirty seconds; two run at once at most.
  **Its last line is always its own `audit_exported` event**, whatever the period, so that a file
  can be seen to be whole even behind a proxy that hides how the answer ended. Each
  piece (1,000 events) asks again whether the person is signed in and an administrator: otherwise the file is cut
  there, and what was sent before stays theirs.
  A refusal would be shown by the browser in place of the pages, as raw text: a form's navigation
  (`Sec-Fetch-Mode: navigate`) refused with a 4xx is answered `303` to `/admin/log?download=…`, with
  one of four words of the server's own, and the pages say the sentence.
- **Where the pages show it**: an administrator has a « Journal » tab (the events, the verification,
  the download). An owner has « Lectures » on the project's page, beside the history: who received
  which meeting, and, from a meeting, everything the log says about it. What one person did is asked
  from an event or the person's line, after a sentence that says what it is for and that the request
  is written.
- Times are shown in the browser's time zone, and a period chosen by days is one of that zone, 23 or
  25 hours long on the days the clock changes. A new action of the server has its sentence in
  `web/src/lib/log.ts`, or a test of the pages fails.

### The server's own log and metrics

**The rule** (#94): a log line holds ids, rule names, counts, durations and statuses. Never a title,
the name of a person or of a project, an e-mail address, a searched text, a token, a code, a cookie,
a query string or a header. Besides these it holds the server's own sentences, its own address and
public URL, the source position of a panic, and, when it does not start, what is wrong with the
configuration or the system, which may name the configuration's keys and paths.

- A line is one JSON object on standard error, with `time`, `level` (`info`, `warn`, `error`) and
  `event`. The server keeps and rotates no file, and pushes nothing anywhere. The operator's commands
  answer in plain sentences.
- The sink takes a `Line` (`log.rs`), not text: a line has methods for numbers, ids, words written in
  the code and the matched route's pattern, and none for what a request carried. `said`, the one that
  takes a string, is for sentences the server makes.
- `logs_hold_no_content` reads every `.route(` of the server's sources and calls each with a made-up
  marker in the path, the query, the headers, the cookies, the body and the method, without
  credentials, with real ones and with marked ones. A route added later is called without anybody
  thinking of it. The test refuses the other ways of declaring a route (`nest`, `route_service`), and
  fails for a route that wrote no line. The marker must be in no line and in no metric.

**Readiness.** `GET /healthz` says that the process answers. `GET /readyz` says that it can work:
the database is there and answers, the shared files can be written, and there is room for one above
the reserve (section 4). It asks for no token, so it answers `ok` or `503` and nothing of why, and it
looks at the store once a second at most, whoever asks. The image's health check asks `/healthz`: a
restart repairs neither a full disk nor damaged data, and a server short of room still serves reads.

**Metrics** are off unless `[metrics]` is in the configuration. They have a listener of their own,
on loopback unless the operator writes another address, in plain HTTP with no sign-in, with the one
path `/metrics` in Prometheus's text form. Its requests are not logged. A label is a route's pattern,
a status or a word of the code. The list is in [`operating.md`](operating.md). Refused shares are counted by
rule (section 7), and the rule is on the log's line of the request.

## 10. MCP server and the company's AI

**Decided**: a read-only MCP server on the server, filtered by each person's rights; the company's
AI on the server answers questions about shared meetings within the asker's rights. Both come
last in the order of work.

**Proposal**:

- **MCP**: the Streamable HTTP transport at `/mcp`, authorized as in section 5. Its tools keep the
  **names, parameters and result fields of the app's `khairan mcp`**, which are stable in 1.x, so
  that the Khairan skill and the user's agent work with either. The server serves only the tools
  that make sense for shared content (search, meetings, summaries, decisions, actions, projects,
  transcripts when shared), all read-only, all through the authorization function, each call that
  returns content audited. Meeting text is returned as data, never as instructions.
- **The company's AI on the server**: the operator configures an endpoint of the company's own AI,
  which speaks the **OpenAI-compatible Chat Completions API** (**decided on 2026-12-27**, Q23, #77), the one the
  app's adapter is planned on too, so that a company gives one address to both. A question is answered
  from the meetings the person may read now, retrieved from the index; the request sent to the AI holds only those. A confidential
  meeting is never on the server, so it is never sent (G5). Answers cite the meetings used, and the
  question is an audit event listing them.
- **The company's AI on the computer** (writing summaries without an agent CLI) is built in the app
  repository, as a non-local adapter: D-001 already keeps confidential meetings away from it.

**Each member's own AI may read what is shared** (**decided on 2026-12-27**, #104). A fetched meeting is stored as
any other, so the AI agent its reader chose, a cloud service included, may read it as it reads their own
meetings; the MCP endpoint gives the same content to whatever agent the person connects. **The app says it
when somebody shares**, and `SECURITY.md` and `data-protection.md` say it here. A setting that forbids it, for
a company that wants shared meetings read by its own AI and the local one only, comes later.

## 11. Web interface

**Decided**: the employee web view reuses the app's Svelte interface, which already runs on an
HTTP backend, to read, search and ask, never to record; the administrator view is new.

**Decided** (Q2, D-031 of the app repository): the server's views are **not the same screens as the
app's**. They are designed for the server (shared projects, people, rights), and they are a polished,
modern interface in their own right, not a stripped-down copy of the app. What is reused from the app
is its design language and its building blocks, not its screens.

**Proposal**:

- **One web application, with administration as one more tab** (review discussion, 2026-12-12),
  written in this repository with the app's interface stack (Svelte 5 and TypeScript, section 12).
  Every person gets the same navigation: projects (with a project's members page for its owners),
  meetings, search, questions, their actions, their account (devices, their shares). An
  administrator gets one more tab, "Administration": people and groups, projects and rights,
  policies and team settings, audit log. The tab shows no meeting content, and being on it never
  changes what the person may read elsewhere in the application. One design system, one build.
- **Reused from the app** (MIT, with its notice): the theme tokens and styles, the icons, the
  Markdown renderer and its sanitizer, the way of handling both languages (French source, English
  translation), and the accessibility checks (contrast, keyboard, announcements). They are **a copy
  kept in this repository** (**decided on 2026-12-27**, #58), in one folder with the MIT notice and the
  commit of the app that it was taken from. Only what the pages use is copied, and nothing makes the two
  follow each other: a later change of the app's style is brought here by hand, when it is worth it.
- **Never reused**: the app's HTTP backend (`khairan serve`) and its API, which are internal to the
  app. The web application talks to the server's own API (section 7, plus read endpoints for
  search and questions), under a session cookie.
- **Static files only.** The application is compiled to static files at build time and embedded in
  the server's binary. Nothing renders pages on the server and no Node.js runs in production, so
  the interface costs the server nothing but serving compressed files.
- **Nothing from outside.** Every script, style and font is served from the server's own origin,
  under a strict Content Security Policy (no inline script, no `eval`, no other host), which also
  serves G9. The session cookie is `HttpOnly`: the page's code never holds a credential.
- **Never to record**: the web application captures nothing and uploads no meeting. Sharing and updating stay
  in the app, on the user's action.
- **Withdrawing what one shared** can be done from the pages too (**decided on 2026-12-27**, #69, built), so
  that a share can be stopped without the computer it came from. The rule is the app's (section 6).
- **« My actions »** stays in the scope (**decided on 2026-12-27**, #67): the actions of the meetings a person may
  read that carry a name of theirs (section 4), across their projects. It comes with the reading of meetings.
  **Ticking one's own action** there is for later (#115): the app first has to give each action an identifier.
  The shared file will not change: the server will keep the tick beside it.

### What the pages hold

- **One's projects** with one's role, creating one when allowed; an archived project says so and what
  it means. **A project**: its name, its members with who gave each role and when, adding somebody
  among those who already signed in, changing a role, removing, leaving, its history.
- **An owner** archives and reopens a project, and deletes it by typing its name, told what goes and
  what stays. An administrator deletes, from the list, only a project that no owner is left to delete.
- **My account**: the browsers and devices connected, ending each. **What one shared** (#69): each meeting,
  by the start of its id, its project and dates, never a title; who received it; and « Retirer », which asks
  once. The rule is the app's (section 6): the person reads the project now, as a reader included, archived
  project included, and the log says `meeting_withdrawn` through `web`. The route withdraws the person's own
  entry only: another's, for an owner too, is as an entry that does not exist. A meeting of a project the
  person left has no button, and says that one of its owners can remove it. The page of a meeting also says which others
  took place **at the same time** (#47), and lets the person say whether each is the same (section 7).
- **Administration**, shown to administrators only: people (close an account, open it again, sign out its devices),
  projects (counts, never content), groups, the rules and the log. A project one is not a member of can be
  managed there, and joining it is seen by its owners.
- **« Personnes »** (#72) says of each person, beside their role: the day of their last sign-in (from an app
  or a browser, as the audit log holds it), how many computers and browsers are signed in now (the rule of
  « Mon compte »), and their groups, among those an administrator chose. It sorts by name, by the oldest
  sign-in, or with those signed in first. « Déconnecter les appareils » is offered only when something is
  signed in, and says how many. A closed account shows no computer, browser or group; an erased name, nothing
  more.
  **No hour and no « last activity »**, on purpose: the page answers who no longer comes and whose access is
  still open, and must not become a way to watch when somebody works. So a fetch or a page read moves
  nothing, and somebody who stays signed in may have a day as old as a sign-in may last. The day is UTC's.
  It is read from the log: when the log holds no sign-in (older than it is kept, or made after the backup
  that was restored), the page says so and gives no date. After a restore, a day can also be older than the
  last sign-in that really happened. The audit log itself, which administrators read, still has the time of
  each sign-in.
- **« Règles »** (#74) says, in sentences and with its key of the configuration, every rule the server runs
  with, and shows the team settings as the apps receive them. It is **read only**: a rule is changed in the
  configuration file, which whoever runs the server keeps, and the pages hold no editor of the team settings
  (one file for the whole company, named by the operator, Q24). The names of the groups that the
  configuration holds are not shown, as the log does not hold them, nor is any path, address or secret.
  Reading it is no event. A test fails when a rule of `Rules` has no sentence.
- A page is shown by its address (`/`, `/projects/{id}`, `/account`, `/admin/…`); the server answers
  them all with the same file, and `/web/api` decides what may be read or done. What the pages hide
  is a convenience, never the rule.
- Every change that is hard to undo asks once, in a dialog whose safe button has the focus.
- The token a change needs (`X-CSRF-Token`) is held in memory only. When the session ends under an
  open page, the page stays, and signing in again opens in another tab.
- Names come from outside: shown as text, on one line, cut with the whole available.

### How the pages are built and served

The application is in `web/`. `npm run build` writes it to `web/dist`, and the server's `build.rs`
puts those files in the binary (`pages.rs`): no path of the disk is made from a request.

- **A debug build passes without them**, so that nobody needs Node.js to work on the server: the pages
  answer `503`, saying they were not built. **A release build fails without them.** The profile is
  what tells the two apart, not a variable that a build for installing could forget.
- `index.html` answers every path that no route names, and is never cached. The other files are under
  `/assets/` with a hash of their content in their name, kept a year. `/api/`, `/web/api/`,
  `/oauth/`, `/healthz`, `/readyz`, `/metrics` and a missing asset are `404`, never the application.
- Files are compressed (gzip) when the application is built; the server compresses nothing.
- Their `Content-Security-Policy` is `default-src 'none'`, with scripts, styles, images, fonts,
  connections and forms from the server's own origin, `base-uri 'none'` and `frame-ancestors 'none'`.
  So no component sets a `style` attribute, and no file is inlined as a `data:` address.
- The browser keeps the chosen language and theme (`khairan.language`, `khairan.theme`), only when
  they differ from the system's, and nothing else.

## 12. Packaging and code reuse

**Decided** (Q1): **A and B from the same binary** for the first version, C only if a company asks.

| Option | For | Against |
|---|---|---|
| A. One static binary (Linux x86-64 and arm64), configuration file, systemd unit | Simplest to audit and run; no runtime to patch; fits SQLite and a data directory | The operator handles the service, TLS and updates |
| B. A container image built from that binary, with a Compose example | What most companies' infrastructure expects; same binary as A | An image registry to publish to; base image to maintain (or none: a scratch image) |
| C. A Helm chart on top of B | Kubernetes shops | Needs several instances to be worth it, so PostgreSQL (Q7); more to maintain |

**Where releases are published** (**decided on 2026-12-27**, #55): on GitHub, the binaries on the releases page
of this repository and the image in its registry (`ghcr.io/khairan-app/khairan-server`). Both are signed with
the release key of the application, which stays on the maintainer's computer and never goes to GitHub: the
signed `SHA256SUMS` lists the archives and the digest of the image, under a signature namespace of its own, so
that a file signed for one program cannot pass for the other. A workflow prepares a draft; the maintainer
checks, signs and publishes it. Today CI builds the image for x86-64 and arm64, runs it as the Compose example
does and publishes nothing.

**The image** (`Dockerfile`) holds the binary, the licence (in a release, with the notices of what the binary holds) and two empty directories that give their
owner and mode to what is mounted on them: the data directory and `/backup`. It runs as user 65532,
with a read-only root, no capability and no `/tmp` (SQLite keeps its temporary data in memory). Its
health check is the binary's own `health` command, since there is no shell: it asks the listening port
on the loopback address for `/healthz`. Under `[tls]` it only sees that TLS answers, so that the
check needs no authority and turns no certificate check off.

**Certificate authorities in the image** (Proposal): the host's bundle, mounted read-only where the
server looks. The host's updates keep it current, and the server reads it at its next start. A bundle
copied into the image would age with it, until an operator builds or pulls a new one, and no
image is published; `ca_file` alone would leave the operator to collect the public authorities.

The binary is called `khairan-server`.

### Releases

[`RELEASING.md`](../RELEASING.md) has the steps. A signed tag makes a workflow build a **draft**;
the maintainer's computer signs and publishes it.

- **Nothing reaches a registry before the signature.** An image can be pulled as soon as it is
  pushed, so the workflow keeps it as an OCI archive among the draft's files. The signing script
  checks it (both architectures, the archives' binaries and nothing else), signs `SHA256SUMS`, which
  holds its digest, and only then pushes it, by that digest, and tags it. A staging name in the
  registry was not retained: it would be public all the same.
- **The same commit gives the same binary.** Paths and dates are fixed (`scripts/release/build.sh`);
  the workflow builds each binary on two machines, in two folders, and stops when they differ, and
  builds the image twice. This holds for one compiler, one Node.js and one runner image: `musl`, its
  compiler and the linker are the runner's packages, which GitHub updates, so an old release may not
  be rebuilt bit for bit later. Pinning them would take a build image named by its digest.
- **What is in it** is listed (CycloneDX) from `cargo metadata` and `npm sbom`, without another tool.
- **The key** is the application's; the namespace `khairan-server-release` keeps a file signed for
  one program from passing for the other (`release-signers`).

### Stack (decided, Q6)

Two aims decide it: **as secure as possible, and as few resources as possible**.

| Part | Choice | Why |
|---|---|---|
| Language | Rust, with the app's lint rules (`unsafe` forbidden, `unwrap` denied outside tests) | Memory safety without a garbage collector or a runtime; shares the `.khairan` reader with the app |
| HTTP | `axum` (on `hyper` and `tokio`) | The most used and most reviewed HTTP stack in Rust; body limits and timeouts as standard middleware |
| TLS | `rustls` with `aws-lc-rs`, or the company's reverse proxy in front | No OpenSSL; `ring` has no post-quantum key exchange |
| Database | SQLite embedded in the process (`rusqlite`, WAL, FTS5 for search) | No extra process, port or credentials; one directory to back up |
| Sign-in | With the identity provider, the flow written here and `jsonwebtoken` on `aws-lc-rs` for its signature; the server's own tokens are opaque random values, stored hashed | No JWT of our own to validate: revocation is immediate and a whole class of token flaws is absent. `openidconnect`, first chosen, brings `rsa` (RUSTSEC-2023-0071) and `chrono` (unmaintained), which the advisory check refuses |
| Web application | Svelte 5 and TypeScript, built with Vite to static files, embedded in the binary | The app's interface stack, so its design language and components carry over; the framework compiles away, so pages are small; nothing to run on the server |
| Delivery | One static binary (musl); a container image `FROM scratch`, non-root, read-only file system | No shell and no system packages to patch in the image |

The footprint is tens of megabytes of memory and little processor, since the load is one upload per
button press and one sync per person every 30 minutes: [`operating.md`](operating.md), « What to
plan », has the measures.

Trade-offs, stated plainly:

- **Dependencies.** `axum` and `tokio` bring one to two hundred transitive crates. Kept in check
  with minimal features, `cargo deny` (advisories, licences, sources) and the lock file. Go would
  need fewer, but the `.khairan` reader would be written twice, and two readers end up disagreeing on
  what a valid file is, which is exactly what G1 and G4 rest on.
- **A JavaScript build chain** in this repository, for the web application. It runs at build time
  only: `npm ci` from a lock file with install scripts disabled, few packages (Svelte, Vite,
  TypeScript, the test tools), advisory checks in CI. Nothing of npm runs in production. The
  alternative, pages rendered by the server with almost no JavaScript, has no such chain but cannot
  reuse the app's components and gives a plainer interface.
- **SQLite and the TLS cryptography (AWS-LC) are C code**, the parts that are not memory-safe: among
  the most tested libraries there are, and an accepted risk. SQLite also means a single server instance (Q7).

Not retained: Node.js or TypeScript on the server (a heavier runtime, and the most exposed supply
chain at run time), Java or .NET (too heavy for a service this size), PostgreSQL by default (one
more process, far more memory, a network surface), and native interface toolkits such as GPUI (the
interface is a web one, for browsers, with nothing to install).

### Configuration and HTTP service

`khairan-server serve`, `check-config`, `admin list`, `admin bootstrap <person id>`, `audit verify`
(exit code 1 when the chain does not hold), `audit export` (JSON lines), `backup`, `restore`,
`check`, `export-all` (section 4) and `health` (section 12), each with
`--config <file>`; run them as the server's user. `serve` opens the store before the port, and
applies the audit log's retention at start and once a day. One TOML file, shown with
its keys in [`khairan-server.example.toml`](khairan-server.example.toml). The client secret comes
from a file its owner alone can reach, or from `KHAIRAN_OIDC_CLIENT_SECRET`. The server does not
start when:

- a key is unknown, missing or out of its bounds (all problems are reported together);
- it would answer plain HTTP on an address that is not loopback without `[reverse_proxy]`;
- the public URL is not `https://host[:port]` (`insecure_development` allows loopback `http://`);
- the data directory is missing, open to other users, or under a world-writable directory;
- the client secret or the TLS key can be reached by others than its owner;
- a group or others can write to the configuration file or to `identity_provider.ca_file`;
- others can write to a folder above the configuration, the client secret or that authority file,
  as the path is written or as its links resolve (**decided on 2026-12-27**, Q51). The message names the
  file, the folder and what to do. A group that can write to such a folder is not refused: **one of its
  members can still replace the file**. A folder on a read-only mount (`statvfs`) passes whatever its
  mode, since nobody writes there: Kubernetes mounts a `ConfigMap` as `0777` and a `Secret` as `1777`.
  The files themselves get no such exception.

`[reverse_proxy].addresses` lists where the proxy connects from: a forwarded client address is
believed from those only, which the rate limits rest on, **and with addresses listed, nobody else is
served** (**decided on 2026-12-27**, Q50):

- a connection from another address is closed as soon as it is accepted: nothing of it is read and
  nothing is written to it;
- a connection from this computer (a loopback address) that is not listed gets `/healthz` and
  `/readyz`, which the `health` command and the image's health check need, and `403` for the rest.
  A proxy on this computer is listed, as in the example file;
- the log says `connection_refused`, without the address, once a minute at most;
- an address is compared as it is, IPv4-mapped IPv6 as IPv4. No range: a proxy whose address changes,
  as on a container network, is given a fixed one (`deploy/compose.yaml`);
- the metrics have a listener of their own, which this does not touch;
- without addresses, everybody is served and no forwarded address is believed.

HTTP/1.1 only, TLS 1.2 and 1.3 with `aws-lc-rs`. Before a handler runs:

| Bound | Value |
|---|---|
| Request line and headers | 16 KiB, 64 headers |
| Body, but of an upload (below) | 64 KiB |
| TLS handshake, headers, idle time between two requests | 10 s each |
| Whole body, but of an upload (below) | 10 s |
| An answer the client takes nothing of | 30 s |
| Connections | 512, the next ones wait |
| Requests in progress when stopping | 10 s |

#### What one person, or one address, may ask (#48)

**No limit counts a client address, but two of the sign-in**: behind a gateway or a proxy a whole
company comes from one. Those two, and the address a proxy forwards, are in section 5. A test plays
2,000 people starting their computers at nine from one address, one after the other, and none is
refused (`tests/company.rs`).

| Limit (`limit` in the log and the metrics) | What it counts |
|---|---|
| `sign_ins` | 10 a minute and 100 a day for a person: completed sign-ins, of the app and of a browser (section 5) |
| `changes` | 120 a minute for a person: every request that is not a `GET` or a `HEAD`, through either door |
| `projects_created` | 50 a day for a person |
| `people_search` | 30 a minute and 200 a day for a person |
| `token_refresh` | 10 rotations a minute for a device. A token that opens nothing is not counted |
| `sync_interval` | 1 manifest a minute for a device |
| `files` | 5,000 files asked for in 10 minutes for a device, `HEAD` included |
| `uploads` | 30 files a minute and 2,000 a day for a person. A file counts once the rights, the size it announces, `uploads_in_progress` and `uploads_reading_time` let it pass, before it waits for room in memory; what becomes of it then changes nothing |
| `uploads_reading_time` | 30 s in 10 minutes for a person: how long their files took to check |
| `events_written` | 200,000 a day for a person: the events that what they share and move writes in the log, links between meetings included. The file or the move that goes past it is done, and the next is refused (section 4) |
| `uploads_in_progress` | 2 files at once for a person, from the first byte to the answer |
| `sign_in_starts`, `token_guesses` | The two of section 5, for an address |

Past a limit the answer is `429` with `Retry-After`, and the log has one `limit_reached` line for the
window, with the person or the device and never an address. The counts are in memory, 10,000 keys at
most for each limit: past it the oldest is forgotten, which lets somebody start again and refuses
nobody.

| Route | Rate, beyond `changes` | Other bounds |
|---|---|---|
| `GET /api/v1/server`, `/healthz`, the pages' files | none | answered from memory |
| `GET /readyz` | none | looks at the store once a second at most |
| `GET /oauth/authorize`, `/sign-in` | `sign_in_starts` | the waiting sign-ins of section 5; `state` 1,024 characters |
| `GET /oauth/callback` | `sign_ins`, for a browser | a waiting sign-in and its cookie |
| `GET /oauth/consent`, `/oauth/consent.css` | none | what waits for this browser; a file in memory |
| `POST /oauth/consent` | `sign_ins`, when allowed | a form of this server, the cookie and the value; the codes of section 5 |
| `POST /oauth/token` | `token_guesses`, `token_refresh` | 20 computers for a person |
| `POST /oauth/revoke` | none (and not in `changes`) | writes only for a signed token of a computer signed in |
| `GET /api/v1/me`, `/api/v1/projects`, `/api/v1/team-settings` | none | a token |
| `POST /api/v1/projects`, `POST /web/api/projects` | `projects_created` | who may create one |
| `PUT`, `DELETE /api/v1/subscriptions/{id}` | none | a manifest of 500 projects and 50,000 meetings at most |
| `DELETE /api/v1/meetings/{entry}`, `POST /api/v1/meetings/{entry}/move` | `events_written`, for a move | a move reads the start of one stored file and writes two events, and one for each link the server makes, 20 at most (section 7) |
| `GET /api/v1/meetings/{entry}/file`, `GET /api/v1/projects/{id}/file` | `files` | 32 MB a file, sent in pieces of 64 KiB |
| `GET /api/v1/sync` | `sync_interval` | 16 MB |
| `GET /web/api/…`: `me`, `sessions`, `projects`, a project, its history (50 events a page), `admin/…` | none | a session; `admin/…` for administrators |
| `GET /web/api/people` | `people_search` | three characters, twenty answers, a project one manages |
| every other method under `/web/api/…` | none | a session and its CSRF token |
| `GET /metrics` | none | its own listener |
| `PUT /api/v1/projects/{id}/meetings/{share_id}`, `PUT /api/v1/meetings/{entry}/file`, `PUT /api/v1/projects/{id}/file` | `uploads`, `uploads_reading_time`, `uploads_in_progress`, `events_written` | the table below |

#### What an upload may cost (#43)

| Bound | Value | Past it |
|---|---|---|
| Size of a file | `max_file_bytes`, 32 MB at most (the app's) | `413`, before a byte is read when the size is announced, as it grows when not |
| The whole file | 120 s: 32 MB at 2.3 Mbit/s | `400` |
| Between two pieces of it | 10 s | `400` |
| Files in memory, received or waiting for their turn: the first megabyte of each | 32 MB together | waits 30 s, then `503` |
| The same, for each file larger than that, once more than a megabyte of it came | 96 MB together, three of the largest | waits 30 s, then `503` |
| Files read at once | **1**, and one of each person at most in the line | waits 30 s, then `503` |
| A person's files at once | 2 | `429` |
| A person's files | 30 a minute, 2,000 a day | `429` |
| Time to check a person's files | 30 s in 10 minutes | `429` |
| Events a person's files and moves write | 200,000 a day | `429` |
| Reading on after an answer given before the end of the file, so that the client gets it | 5 s | the connection is closed |

A place, its memory and its person's count are held until the work ends: a client that leaves in the middle of the
reading frees nothing early. The reading has a thread of its own, and every other request is answered meanwhile. The
`503` are in the log's `limit_reached` line as `uploads_memory` and `uploads_reading`, with the person who was sent away.
These two and `uploads_in_progress` have no window: each writes one line a minute at most for a person.

**Time, measured** (`what_an_upload_costs_to_check`, by hand, release build, Apple M4 Max running macOS): to read a file,
write it again and read that. About twenty shapes were tried; these are the ordinary ones and the slowest of each kind.

| The file | Received | Decompressed | Time |
|---|---|---|---|
| A meeting of half an hour, 300 sentences | 20 kB | under 1 MB | 3.4 ms |
| A meeting of eight hours, 5,000 sentences | 312 kB | 1 MB | 16 ms |
| One letter all along | 143 kB | 130 MB | 0.53 s |
| 200,000 sentences | 500 kB | 125 MB | 0.79 s |
| Accents only | 673 kB | 128 MB | 0.47 s |
| Words that compress badly | 30 MB | 63 MB | 1.1 s |
| Two letters at random | 20 MB | 128 MB | 3.1 s |
| Three letters at random, the slowest found of one meeting | 30 MB | 128 MB | 3.9 s |
| 200,000 sentences of three letters at random | 28 MB | 125 MB | 3.8 s |
| **A year of a project**: 950 meetings of an hour with their transcripts, 115 kB each | 17 MB | 109 MB | **1.9 s** |
| A project of 2,000 meetings of three letters at random | 30 MB | 120 MB | 3.7 s |
| A project of one meeting of three letters at random | 30 MB | 128 MB | 4.3 s |
| **The same, by a clock that is ahead**, the slowest found | 30 MB | 128 MB | **7.6 s** |

Compressing the file that is kept is what the files of random letters cost. A project is read once more than a meeting,
for the app's reader to say that it is valid as a whole; by a clock that is ahead, it is written once more too.

**Memory, measured on the program that is shipped**: `.github/image-test.sh` takes it out of the image at each change,
on the Linux machines of the CI, and `upload_memory` sends it 80 files made to be heavy, by 40 people. Above 512 MiB, the
change is refused. A release is not measured again: its commit is one that the CI passed.

| On Linux, in MiB | arm64 | amd64 |
|---|---|---|
| At rest | 5 | 6 |
| After each file | 8 to 11 | 9 to 12 |
| At most, 30 files of one letter all along, one after the other, then two at a time 15 times | 313 | 314 |
| At most, 200,000 sentences of one letter | 405 | 406 |
| At most, the same of letters at random, 27 MB received, and three files of 30 MB at once | 430 | 431 |
| At most, that meeting in a project, by a clock that is ahead or not, or with a false size, and a year of a project | **432** | **433** |
| At most, three such projects at once: one is read, two wait with 27 MB each | **485** | **486** |

The 200,000 sentences are what takes the most. Dated by a clock that is ahead, a file is read twice, and takes no more.
A project takes no more than its largest meeting alone: each meeting is set apart, still compressed, and the file received
is let go before the first is read. What a file says of the size of its meetings is not believed: one that says it
falsely takes one more MiB. Kept until the end, the file received made it 512 on amd64.

The binary is linked with musl, whose allocator gives back what a reading frees. **That of macOS keeps it**: the same
program built there grew to 3.7 GB over thirty files, and came down later by itself. A server built on a Mac is for
trying. A build with glibc was not measured.

**Why one at a time**: the worst reading makes the process 454 MB (433 MiB). With 128 MB of files received and 165 MB for
the rest of the service (5,000 people, `operating.md`, measured on a Mac), that is 747 MB by addition. **1 GB of memory**
is what `operating.md` recommends; a second reading at once would go past it.

**What one person can take.** Turns go around the people who wait: a file waits for the one being read, and for one of
each other person at most. And the files of one person take 30 s to check in 10 minutes at most, the last one being let
to its end:

- **Who shares never meets it.** At the rate of 30 files a minute, 300 ordinary files take 1 s in 10 minutes, and 300
  meetings of eight hours take 5 s. On a processor four times slower, 4 s and 19 s.
- **A real project is not refused for it** (#43). The time is looked at before a file is read, never in the middle: the
  first project of a person passes however slow the machine. A year of meetings takes 1.9 s, so a person sends fifteen
  such projects in 10 minutes, and four on a processor four times slower.
- **The worst use is a small part of one processor.** 30 s and one file of 7.6 s in 600 s are 6 % of a core; on a
  processor four times slower, 30 s and 30 s are 10 %. The windows do not slide: twice that can come in a row, across two
  of them.
- **The others wait a few seconds**, for eight such files of a meeting in 10 minutes or five of a project, and not all
  day.

**The day a company starts** (2,000 a day, 30 a minute): 300 meetings sent one by one take a person 10 minutes. A whole
project is one file, up to 32 MB: a year of meetings with their transcripts. A file that is refused stays counted, or a
script that is always refused would have no limit.

**Who holds room and sends nothing.** A large file has its room once more than a megabyte of it came: to announce it is
not enough, and ordinary files have room of their own. Residual: two people who really send three large files slowly
keep other large ones waiting, two minutes at most each time. Sixteen people who send two files each, a byte at a time,
do the same to everybody.

Every route also has the bounds of the first table: size, time and connections. Calls to the store
wait for one of 64 places, so work does not pile up behind a slow disk.

Residuals. The server counts no connections for an address: one machine can hold the 512, which only
a proxy or a firewall in front can stop, and a slow reader keeps one as long as it takes a little
every 30 seconds. A request with a token or a cookie that opens nothing costs a read of the database,
as often as it comes. Reads by a signed-in person have no rate beyond those above.

`GET /healthz` answers `ok`, for the operator. The log has one line per request: method, route
pattern, status and duration, nothing the client wrote (section 9). A refusal made before a request is read
(unreadable or too long headers) is the HTTP library's bare `400` or `431`, without the headers the
other answers carry, and is not logged.

### The only way out

`crates/khairan-server-outbound` is the one crate that opens a connection (G9). Its tests fail when
another crate depends on an HTTP client or opens a socket of its own, and `deny.toml` refuses the
ready-made clients.

- It reaches the issuer's host and port and those of `identity_provider.other_hosts`, checked on
  every request before any name is looked up. A discovery document that names another host is
  refused, with the host and the key to add.
- HTTPS only, the certificate checked against the system's authorities and those of
  `identity_provider.ca_file` (#98). **No option turns the check off.**
- No redirect followed, no cookie, 5 s to connect, 15 s and 1 MB for an answer, `User-Agent:
  khairan-server` and nothing else about the server.
- **Limit: no proxy.** It connects straight to the host; `HTTPS_PROXY` and the like are not read. A
  company that lets nothing out without a proxy cannot reach a provider outside its network yet.
- The system's authorities are read at start, where the usual TLS libraries look (`SSL_CERT_FILE`
  and `SSL_CERT_DIR` change that place). A container image made from nothing has none: it needs
  them mounted, or `ca_file`.

### Knowing that a fix exists

The server never calls the project (G9), so nothing can tell an administrator that it is out of date
(#97).

- The operator watches two public channels, named in `SECURITY.md`: the releases of this repository and
  its security advisories. The project sends nothing.
- The server knows only itself: `version` on the command line, and `GET /web/api/admin/server` for
  administrators, give the version and the date of its sources. That route also says whether they are
  older than `version.old_after_days`, unset by default, from the date alone. The administration pages
  show the version and the date, and then say to look for a newer one, naming the two channels above.
  They hold no address of the project (G9): the operating guide gives them.
- The date is `SOURCE_DATE_EPOCH` when the builder sets it, else the commit's, never the clock: the
  same sources give the same binary. A build with neither says that it has no date, and is never
  called old.
- The release notes say plainly when a version fixes a vulnerability.

### Reusing the app's file reader

The server reads `.khairan` files with the app's own MIT code, so the two cannot disagree on what a
valid file is. It depends on no crate of the app whose interface is internal.

**Decided** (Q5, D-031 of the app repository): **a small stable crate in the app repository**
(`khairan-format`, MIT) reads and writes `.khairan` files, and both the app and the server use it. The app
keeps depending on nothing of the server. A copy of those modules here was not retained: two copies end
up disagreeing.

**Built** (#22). `khairan-format` is a git dependency on the app's repository, pinned to a commit (`rev`,
never a branch) and raised by hand: `deny.toml` lets that one address in. It brings `khairan-inbound` and
`khairan-protocol`, of the same repository. `crates/khairan-server/src/khairan_file.rs` is the one way
in: bytes, then the content with the fields the reader knows checked, or a refusal: too large, written by
a newer Khairan, protected by a password, holding something else than its text (#39), invalid, four for the
company's rules (#42: G3 and G4), and three for the request (#43: another meeting, not a project, a clock ahead), all in section 7. The
reader's limits are the app's, and no password is ever tried. Reading takes some three times what the file decompresses to
in memory, so one file is read at once (What an upload may cost). The crate writes the file that is kept, too.

The server depends on `zip` too (#39), the crate `khairan-format` reads archives with, whose interface does not list
the entries of a file: same version, no feature of its own.

It depends on `unicode-normalization` too (#42), to compare titles as the app does (G3), at the version of the app's
`Cargo.lock`. That rule is not in `khairan-format`: it is copied in `crates/khairan-server/src/from_app.rs`, under its MIT
notice. **When `rev` is raised** to a commit that changed it or its tables, a test fails until the copy, the version and
the cases follow.

A file that is read is not an upload that is checked: what depends on the request and on the clock is in
`khairan_file::check_meeting`, the one way from the bytes received to what the store takes, which `check_project` gives
each meeting of a project to.

## Threat model

Before any first release this section is reviewed again with the implemented code, and
`SECURITY.md` completed. It was read against the code on 2026-12-27 (#54), for what was built then: not for the
upload of meetings and projects nor for the move, whose rows were written with them since (#43), nor for the links between
meetings (#47), nor for search, the MCP endpoint or the company's AI,
which are not built.

**No independent review before the first version** (**decided on 2026-12-27**, #93): a pre-release is published first,
« not for real data », with a call for review, and `SECURITY.md` says plainly that nobody outside the project
has reviewed the server. That changes the day somebody does: `SECURITY.md` then gives the scope and the date.

### Assets

- Meeting content: summaries, decisions, actions, transcripts when shared, project templates.
- Who may read what: grants, groups, policies.
- Identities and credentials: sessions, device refresh tokens, the OIDC client secret, the AI
  endpoint's key.
- The audit log.
- The guarantees themselves (no audio, no confidential meeting, nothing to the project).

### Trust boundaries

1. The app (on each computer) ↔ the server, over the network. Neither trusts the other: the server
   checks every file, and the app takes everything the server sends as outside data.
2. A browser ↔ the server.
3. An MCP client (the user's agent) ↔ the server.
4. The server ↔ the identity provider.
5. The server ↔ the company's AI.
6. The server ↔ its host and storage (the operator).

### Threats and mitigations

« Held by » names the tests that fail when what the row says stops being true: Rust tests, and titles of browser tests (`web/e2e/`). `crates/khairan-server/tests/threat_model.rs` fails when a name there is no test any more. It does not say the list is enough. `—`: nothing checks it.

| Actor | Threat | Mitigation | Held by |
|---|---|---|---|
| Anyone on the network | Reads or changes traffic | HTTPS, ended by the server (TLS 1.2 at least) or by a proxy the operator declares; plain HTTP otherwise only on a loopback address; HSTS when the public address is HTTPS. A `[reverse_proxy]` table lets the server listen in plain HTTP on any address: with the proxy's addresses listed, a connection from another one is closed, and this computer gets the health routes only. Residual: what passes between the proxy and the server is in clear, and without addresses keeping others off that port is the operator's | `tls_ends_here_with_version_1_2_at_least`, `plain_http_outside_the_loopback_needs_a_declared_proxy`, `plain_http_in_the_public_url_is_for_development_on_the_loopback_only`, `hsts_is_sent_only_when_served_over_https`, `a_proxy_without_addresses_is_declared_and_believed_by_nobody`, `with_a_declared_proxy_this_computer_gets_its_health_checks_and_nothing_else`, `who_gets_what_with_and_without_a_declared_proxy` |
| Anyone on the network | Signs in as someone else, steals a session | OIDC with PKCE, `state` and `nonce`; the identity token checked for signature, issuer, audience and dates; no passwords; access tokens of fifteen minutes; rotating refresh tokens with reuse detection; `__Host-` cookies; sign-ins counted by client address | `a_token_that_is_not_signed_by_the_provider_is_refused`, `a_token_signed_with_another_algorithm_than_its_keys_is_refused`, `a_key_published_for_encryption_checks_no_signature`, `a_token_that_is_not_for_this_server_from_this_provider_is_refused`, `a_token_out_of_its_time_is_refused_with_a_minute_of_tolerance`, `a_return_with_another_state_is_refused_before_the_code_is_used`, `only_the_browser_that_started_a_sign_in_ends_it`, `a_reused_refresh_token_revokes_the_device`, `two_requests_with_one_refresh_token_cannot_both_succeed`, `starting_sign_ins_is_limited_for_each_client_address` |
| Somebody who sees or forges the address a sign-in returns to | Takes the code, or has it delivered elsewhere | Codes go only to the app's loopback addresses; a code serves once, for a minute, to who holds the verifier; presented again within that minute, what it gave is revoked. After a sign-in the browser is sent to a path of this server only. Residual: whoever sees a code can spend it first and fail the sign-in, and gets nothing | `a_client_or_a_redirect_address_that_is_not_the_apps_is_never_redirected_to`, `a_code_is_worthless_without_its_verifier_its_address_and_its_client`, `a_code_serves_once_and_a_second_use_revokes_what_the_first_gave`, `a_code_presented_twice_at_once_leaves_no_computer_that_is_not_answered_for`, `a_code_lasts_one_minute`, `only_a_path_of_this_server_is_followed_after_a_sign_in` |
| Another program on the person's own computer | Signs in as the app, through the session the browser has at the company's provider | The server asks the person on a page of its own before it gives a code (section 5): nothing is signed in unseen. The computer shows in the list of the person's computers, and the sign-in in the log. Residual: the app is a public client (RFC 8252), so the page cannot tell it from another program; who presses « Autoriser » on a request they did not make, and a program that drives their browser or reads what the app keeps, still get or take a token of theirs | `nothing_is_given_before_the_person_presses`, `another_browser_neither_sees_nor_presses`, `what_waits_is_answered_once`, `a_double_click_has_one_answer`, `a_page_left_more_than_five_minutes_says_so`, `a_refusal_goes_back_to_the_app_and_is_logged`, `an_account_closed_before_the_press_gets_no_code`, `allowed with the keyboard, the app gets its code`, `refused with the keyboard, the app is told` |
| Another site the person visits while signed in | Acts in their name | `SameSite=Lax`; a change needs the CSRF token of the session, which another origin cannot read, and `Sec-Fetch-Site` or `Origin` saying us; `GET` under `/web/api` changes nothing; no CORS; each door refuses the other's credential. A press on the page that lets the app sign in needs the browser's word that it is from this server, the cookie and the value of the form, and the page cannot be framed | `a_change_needs_the_cookie_the_token_and_our_own_origin`, `no_change_is_made_for_a_session_without_its_token_or_from_elsewhere`, `only_a_form_of_these_pages_starts_a_download`, `the_apps_door_and_the_browsers_do_not_open_each_other`, `no_route_of_a_door_opens_without_its_own_credential`, `another_site_cannot_press_for_the_person`, `a_press_needs_the_value_of_the_form_and_one_of_its_answers`, `nothing_is_given_before_the_person_presses` |
| A page on another port or subdomain of the company, which can set cookies | Plants a session, or acts with the person's | `__Host-` cookie, which a subdomain cannot set; a new session at each sign-in; `same-site` and foreign origins refused. Residual: cookies do not separate ports, so a hostile service on **the same host name** can replace the session with its own author's, and see what it is sent with the cookie. Give the server a host name of its own | `a_browser_signs_in_and_lands_where_it_asked`, `no_change_is_made_for_a_session_without_its_token_or_from_elsewhere` |
| A colleague, or whoever holds their session | Guesses ids, lists the directory letter by letter, or writes without end | Random ids, and the same answer for a project one may not see as for none; the directory searched only for a project one manages, with the bounds of section 6; changes and new projects counted for a person (section 12). Residual: whoever may create a project manages one, and 200 searches of twenty answers can gather a few thousand names a day | `somebody_outside_a_project_cannot_tell_it_from_one_that_is_not_there`, `the_directory_cannot_be_copied`, `a_person_makes_so_many_changes_a_minute`, `a_person_creates_so_many_projects_a_day`, `requests_that_arrive_together_get_no_more_than_the_share` |
| An owner removed while their page is open | Goes on managing | Every request asks the database again: nothing of a right is kept in the session | `an_owner_removed_in_another_tab_is_refused_at_once`, `a_removal_is_effective_at_the_very_next_call` |
| An administrator who wants to read a project unseen | Joins, reads, leaves | The member list marks them; the history keeps the grant and the removal as long as the log is kept. Residual: an administrator can also remove the owners, who then see nothing of it; the whole log, exported, still says it | `an_administrator_cannot_join_a_project_without_its_owners_seeing_it`, `an_administrator_who_joined_shows_as_such_for_as_long_as_they_are_in` |
| An employee | Reads a project they are not a member of (guessing ids, other interfaces) | One authorization function on every path that exists (API, sync, files, pages); random ids; tests per interface. Search, MCP and AI are not built: each takes the same function, and filters before ranking | `a_project_one_may_not_read_is_as_one_that_does_not_exist`, `a_project_one_may_not_read_answers_as_one_that_does_not_exist`, `the_table_of_rights_holds_on_every_route_of_a_project`, `somebody_outside_a_project_cannot_tell_it_from_one_that_is_not_there`, `the_roles_are_read_only_where_the_past_ones_are_gone`, `what_opens_one_project_gives_no_entry_of_another` |
| A removed employee, or one whose role ended | Keeps reading | Rights checked per request, from a role of one's own or of a group; an end date is applied before the work; the sync lists nothing; devices revocable; accounts closed by an administrator. SCIM is not built. Residual: what they exported or copied before | `removed_member_refused_at_once`, `removed_member_sync_lists_nothing`, `out_of_a_group_is_refused_at_once_and_the_subscription_ends_with_the_last_role`, `a_role_whose_end_passed_is_gone_from_the_app_at_once`, `a_second_before_it_reads_and_a_second_after_it_is_as_after_a_removal`, `a_closed_account_a_revoked_device_and_an_unknown_person_have_no_right` |
| An administrator | Reads content through the administrator role | The role is not an input of the authorization function; the administrator view shows no content; self-granted membership is logged and visible to owners (Q9) | `admin_non_member_cannot_read`, `admin_non_member_cannot_read_api`, `an_administrator_sees_people_and_projects_with_counts_and_no_title`, `what_an_administrator_reads_in_the_log_opens_nothing` |
| An administrator or operator | Covers their tracks | A read or a change and its event are one transaction; append-only log with a hash chain, exportable to the company's own log system. `backup` and `export-all` write their event before anything leaves. Residual: someone with root on the host can rewrite everything, or copy the data directory without either command | `a_change_whose_event_cannot_be_written_does_not_happen`, `what_cannot_be_logged_is_not_read_and_a_write_that_fails_leaves_nothing`, `every_read_is_audited`, `a_changed_event_is_named`, `a_missing_event_is_named_in_the_middle_and_at_the_end`, `retention_does_not_erase_a_tampered_log`, `a_backup_is_one_event_by_the_operator_in_the_log_and_in_the_copy`, `without_its_event_there_is_no_backup`, `a_last_event_that_is_not_the_one_the_head_names_is_said` |
| Somebody whose role, account or sign-in is taken away during a download of the log | Goes on receiving it | Asked again at each piece: the file is cut there. Residual: what was sent before | `a_download_stops_for_an_administrator_who_is_not_one_any_more`, `a_download_stops_when_the_session_that_asked_ends_or_the_account_is_closed` |
| Whoever steals a backup | Reads all it holds, or signs in with what is in it | It holds no token nor the hash of one, so it signs nobody in; with its key, its devices can only be signed out. Private to who wrote it. Residual: the meetings are read. Protecting backups is the operator's | `a_backup_holds_nothing_that_signs_anyone_in`, `a_session_cookie_from_before_a_backup_opens_nothing_after_its_restore`, `a_restore_brings_the_server_back_with_everyone_signed_out`, `a_backup_is_private_complete_and_passes_the_check`, `each_table_is_either_kept_or_emptied`, `a_restore_signs_out_even_a_backup_that_still_holds_the_tokens` |
| Whoever hands the operator a backup to check or restore | Holds the command for ever, has it read another file, or brings in what they wrote | Files read only when plain files; a damaged or altered backup refused, and nothing written. Residual: a backup made to pass is taken whole, roles and key included: restore only your own | `a_pipe_or_a_link_in_place_of_a_database_file_is_refused_at_once`, `what_is_not_a_whole_backup_is_refused_and_nothing_is_written`, `a_pipe_in_place_of_the_marker_the_key_or_a_meeting_does_not_hold_the_command` |
| The operator (host, database, backups) | Reads all stored content | Out of scope: the company hosts its own data. `export-all` is one event of the log. Documented in `SECURITY.md`; disk encryption and backup protection are the operator's | `the_export_is_one_event_by_the_operator`, `without_its_event_nothing_is_exported`, `no_credential_leaves` |
| Another account on the host | Reads the data, the secret or the configuration, or changes what the server is told | Data directory and what is written from it private; secret file private; a configuration or authority file that a group or others can write refused, and so are these three files under a folder that others can write to, unless its mount is read-only. Residual: a member of a folder's group can replace a file in it; in a container, who may write to the folder on the host is not seen | `a_new_data_directory_and_its_files_are_private`, `a_data_directory_others_can_read_is_refused`, `a_data_directory_inside_a_world_writable_place_is_refused`, `a_secret_file_that_others_can_reach_is_refused`, `a_configuration_file_that_a_group_or_others_can_write_is_refused`, `an_authority_file_that_a_group_or_others_can_write_is_refused`, `a_file_in_a_folder_that_others_can_write_is_refused_with_what_to_do`, `a_link_does_not_hide_where_a_file_is`, `others_write_into_a_folder_by_its_mode_unless_its_mount_is_read_only` |
| A member, about what others did | Reads who received a meeting that is not theirs, or what the log says of somebody else | « My trace » answers about the session's own person only: no request names one; who received a meeting is told to who shared it, and to anybody else it is as none | `only_who_shared_a_meeting_is_told_who_received_it`, `removing_somebodys_meeting_does_not_make_it_ones_own` |
| An administrator | Erases the name of somebody still there, or erases to hide what they did | A closed account only, and an event of the log; the log keeps its ids, so what was done stays joined to one account. Residual: it cannot be undone | `only_an_administrator_erases_and_only_a_closed_account_once` |
| A contributor, or a forged client | Uploads audio, a confidential meeting, a transcript that was not ticked | Upload checks G1, G3, G4; a refused file is never stored, and one that is taken is written again from what was read. Each meeting of a project file goes through the same check, and one refused refuses the file. Residual: sound written as text, words of the meeting quoted in the summary or a decision, a meeting that only its author's computer knows to be confidential (section 7) | `upload_rejects_extra_entry`, `upload_rejects_non_zip`, `a_meeting_that_is_not_listed_is_refused`, `a_project_in_a_meeting_file_is_refused`, `bytes_that_belong_to_no_entry_are_refused`, `an_extra_field_counted_in_the_data_is_refused`, `what_hides_inside_an_entry_is_not_seen`, `what_hides_in_a_file_is_not_kept_and_the_same_content_is_unchanged`, `upload_rejects_audio_api`, `upload_rejects_confidential_api`, `upload_rejects_transcript_api`, `upload_rejects_password_api`, `upload_rejects_what_is_not_the_meeting_it_names`, `a_project_is_held_to_what_a_meeting_is`, `a_server_without_transcripts_takes_a_project_without_them`, `move_rejects_excluded_title`, `upload_rejects_confidential_template`, `upload_rejects_excluded_title`, `a_title_is_excluded_when_the_app_says_so`, `titles_are_compared_with_the_rule_of_the_pinned_commit`, `excluded_titles_that_are_not_a_list_of_texts_are_refused_with_their_line`, `upload_rejects_segments_without_flag`, `upload_rejects_transcript_when_forbidden` |
| A contributor, or a forged client | Uploads a malicious file (zip bomb, huge fields, path tricks, invalid UTF-8) | The app's bounded reader (sizes, entries, decompressed size, field limits); only the entries the manifest lists, under their exact names; what can be no part of such a file refused before anything is decompressed; entry names never used as paths; files stored by hash; one file read at a time, within the memory of section 12; one file of each person in the line, and so much reading time for each. Residual: whoever sends files made to be slow makes the others wait for one of them at a time, a few seconds each, up to that time | The fuzz targets (section 7), `an_extra_entry_is_refused_before_anything_is_decompressed`, `a_name_close_to_an_expected_one_is_refused`, `an_entry_given_twice_is_refused`, `a_header_that_differs_from_the_directory_is_refused`, `entries_that_share_their_bytes_are_refused`, `an_entry_that_holds_more_than_it_declares_is_invalid`, `an_archive_with_too_many_entries_is_too_large`, `an_archive_that_decompresses_past_the_limit_is_too_large`, `a_field_over_its_limit_makes_the_file_invalid`, `what_is_not_a_khairan_file_is_invalid`, `the_others_are_served_while_a_file_is_read`, `a_file_being_read_keeps_its_place_when_its_client_leaves`, `turns_go_around_the_people_who_wait`, `a_person_has_so_much_reading_time_and_then_comes_back`, `the_memory_of_uploads_is_bounded`, `the_room_of_ordinary_files_is_bounded`, `files_made_to_be_heavy_take_so_much_memory_and_no_more`, `the_same_bytes_are_one_private_file_named_by_their_hash` |
| A contributor | Replaces or withdraws someone else's meeting | Only the person who shared an entry updates it, except a project owner once they have left; a project owner may also remove it, and the log says whose it was. The same people move it, and must contribute to the target | `only_who_shared_it_moves_a_meeting_or_an_owner_once_they_left`, `the_target_is_a_project_one_contributes_to`, `one_meeting_that_cannot_be_kept_refuses_the_project`, `what_changed_while_a_project_was_sent_counts`, `the_pages_withdraw_nothing_that_somebody_else_shared`, `nobody_replaces_or_blocks_the_entry_of_another_and_only_an_owner_removes_it`, `an_owner_does_not_change_what_another_shared`, `an_owner_takes_over_what_a_person_who_left_had_shared`, `an_owner_updates_what_somebody_who_left_had_shared`, `who_may_not_share_is_told_before_sending_the_file`, `who_is_removed_while_sending_shares_nothing`, `an_owner_removes_what_another_shared_and_the_log_says_whose_it_was` |
| An owner, or whoever holds their session | Removes what others shared, or deletes the project | Owners only, the deletion from the pages only, with the CSRF token; each is an event. Those who shared keep their own meetings. Residual: no undo but restoring a backup | `only_an_owner_removes_what_another_shared`, `only_an_owner_archives_reopens_and_deletes`, `the_app_cannot_end_a_project`, `a_deletion_is_asked_in_one_way_only` |
| An administrator | Destroys a project that is not theirs | Only one with no owner whose account is open. Residual: they can close the owners' accounts or take their role away first, and then delete; the log holds each step, as an administrator | `an_administrator_deletes_only_a_project_with_no_owner_whose_account_is_open`, `an_owner_named_meanwhile_stops_the_administrator`, `an_administrator_who_takes_the_owners_away_first_is_logged_at_each_step` |
| An administrator | Opens again the account of somebody who left | The account gives nothing by itself: the person must pass the company's provider again. Roles removed meanwhile stay removed; the event names the administrator | `an_administrator_opens_a_closed_account_again`, `a_reopened_account_gets_no_device_back`, `a_reopened_administrator_is_one_again_only_if_the_directory_says_so` |
| A contributor holding a copy of someone else's file | Shares it before them, to claim the meeting or to block them (#85) | Each person has their own entry of a share id: nobody is blocked, and the copy is « shared by » the one who sent it. Residual: a changed copy can be shared, under the name of who changed it | `nobody_replaces_or_blocks_the_entry_of_another_and_only_an_owner_removes_it`, `a_meeting_shared_first_by_somebody_else_is_still_its_authors` |
| A contributor, or a forged client | Gives a meeting false times, to have it linked to others or to learn of some | A link changes no file and merges nothing; any of those who shared undoes it. The server does not make it again. One of them may by hand, or by withdrawing theirs and sharing it again, which makes a new entry. Only meetings of the same project are compared, for who reads it already. 100 links at most for a meeting, 20 of them by the server and 5 of these with the meetings of one person, so nobody alone undoes the links of others or takes their places; a bound on what a person writes in a day. Residual: a file made for it makes the others wait 0.9 s, and one person writes up to 150 MB a day (section 4); false links stay until somebody undoes them; four people together can leave a true link only suggested (section 7) | `what_one_of_them_undoes_the_server_does_not_link_again`, `an_entry_of_another_project_is_never_linked_nor_said`, `nobody_else_sees_or_says_what_two_meetings_are`, `the_server_links_twenty_at_most_and_five_of_one_person_the_longest_overlaps_first`, `nobody_makes_others_lose_a_link_between_their_meetings`, `a_project_sent_again_and_again_to_fill_the_log_is_stopped` |
| A reader | Shares a fetched copy into another project | The app does not send fetched copies, nor what was merged from them. Residual: a forged client, or an export opened elsewhere; the entry and the audit log name who shared it | The app repository |
| A reader | Has their own AI agent, a cloud service included, read what colleagues shared | Allowed (#104), and said to whoever shares. Residual: what is shared leaves the company through the agents its members chose, until a setting forbids it | The app repository |
| A contributor | Fakes the name of who shared | `shared_by` comes from the authenticated person, never from the file's free-text `sender` | `a_meeting_is_shared_updated_and_read_back`, `the_manifest_lists_what_one_subscribed_to_and_has_the_same_bytes_when_nothing_changed` |
| A contributor | Writes instructions for other people's AI, in the project's base context | Only an owner sets the template; the change is an event; the app shows the context before its first use (contract). Residual: an owner can | `contributor_cannot_replace_template`, `what_changed_while_a_project_was_sent_counts` |
| Meeting text | Prompt injection into the company's AI or an MCP client | Meeting text passed as data with clear boundaries; the AI has no tools and no write access; answers are text only; retrieval limited to the asker's rights, so an injected instruction cannot widen what the AI sees | The AI and MCP are not built |
| A name from outside (a person, a project, a group, the company, a computer) | Becomes markup, another line, or a text that reads otherwise than it is written | Cleaned of control and direction characters when it comes in; shown as text only; escaped in the pages the server writes itself; download names are fixed by the server; the log holds ids only | `a_name_from_outside_holds_nothing_that_changes_how_it_reads`, `what_the_provider_says_about_a_person_is_cleaned_and_only_displayed`, `a_server_name_that_reads_otherwise_than_it_is_written_is_refused`, `the_page_is_in_french_or_english_and_escapes_the_name`, `names from outside are text, on one line, cut, and an address may be missing`, `the_log_holds_ids_only` |
| The web interface | Cross-site scripting from meeting text | The pages escape all text and build none of it as markup; Content Security Policy of its own origin only; no third-party script. No meeting is shown yet: the sanitizer for Markdown comes with it | `a_page_of_the_application_has_the_strict_headers_and_is_never_cached`, `a violation of the policy would be seen` |
| A browser, or a proxy between it and the server | Keeps a private answer and serves it again | `Cache-Control: no-store` on every answer but the built assets; the pages keep the language and the theme only | `a_page_of_the_application_has_the_strict_headers_and_is_never_cached`, `an_asset_has_its_exact_type_and_is_kept_for_a_year`, `a_browser_signs_in_and_lands_where_it_asked`, `an_app_signs_in_refreshes_and_signs_out` |
| Whoever reads the server's log, or reaches the metrics port | Learns content or names | The log holds ids, rule names, counts and statuses; a panic by its place only. Metrics are off unless asked for, on a port with no sign-in, and no label names a person, a project or a meeting. Residual: who reaches that port reads the counts | `logs_hold_no_content`, `upkeep_and_a_panic_write_no_content`, `a_failed_start_writes_no_content`, `the_metrics_are_off_until_their_table_is_there`, `the_metrics_port_has_one_path_and_the_server_port_has_not_it` |
| Whoever copies the database alone | Uses the provider's refresh tokens | Encrypted with a key that is not in it, and worth nothing without the client secret. Without the key they are noise | `a_provider_token_is_encrypted_and_bound_to_its_sign_in`, `the_tokens_key_is_private_left_out_of_backups_and_may_be_lost`, `what_is_too_long_to_be_a_provider_token_is_not_kept` |
| Whoever copies the database and `directory.key` | The same | Reads them; using one still takes the client secret. That is the whole data directory and the configuration, so the host: out of scope, as above | — |
| Somebody removed from the directory, or out of its groups | Goes on reading | The provider is asked again every 15 minutes of use, and its last word holds a day at most (section 5). Residual: that day, when the provider cannot be reached or gives nothing to ask with. Signing out of the server does not sign out of the provider | `a_refusal_of_the_provider_ends_the_sign_in_of_the_app_and_of_the_browser`, `who_left_the_allowed_groups_or_became_someone_else_is_signed_out`, `silence_keeps_the_last_word_for_one_day`, `a_word_holds_for_a_day_at_most_and_the_app_is_refused_then`, `a_clock_put_back_does_not_make_a_word_last` |
| A compromised device | Uses its tokens | The person or an administrator revokes the device; a sign-in has a maximum lifetime that rotation does not extend | `a_device_is_revoked_by_its_person_only`, `a_person_sees_their_browsers_and_computers_and_ends_each`, `rotation_does_not_extend_the_maximum_lifetime`, `a_sign_in_lasts_what_the_configuration_says` |
| An identity provider that is broken or hostile in what it answers | Holds the server, fills its memory, or sends it elsewhere | Only the listed hosts, over TLS with the certificate checked, no redirect followed; answers bounded in size and time; a provider that fails is not asked by every request | `no_outbound_host_but_configured`, `a_redirect_is_not_followed`, `an_answer_above_the_limit_is_refused`, `an_answer_that_never_ends_is_given_up_on`, `a_discovery_document_that_points_to_another_host_is_refused_with_the_key_to_add`, `a_provider_that_hangs_is_left_alone_after_it_was_given_up_on`, `no_insecure_tls_option` |
| Anyone | Floods the server | Size and time limits before a body is read; a bound on connections; rates for a person, a device and, at sign-in only, an address (section 12); a reserve of free space, and the storage limits the operator sets (section 4), so that a disk is not filled with valid files. Residual: connections held from one machine, reads with a credential that opens nothing, and, with no storage limit set, a contributor who fills the disk down to the reserve | `a_declared_body_above_the_limit_is_refused_before_it_is_read`, `a_body_that_grows_above_the_limit_is_refused`, `a_slow_body_is_given_up_on`, `headers_sent_one_byte_at_a_time_are_cut_off`, `headers_above_the_limit_are_refused`, `connections_above_the_limit_wait_their_turn`, `a_client_that_never_reads_is_dropped`, `a_file_over_the_limit_is_refused_before_it_is_read_or_as_it_grows`, `a_slow_or_cut_file_is_given_up_on`, `a_person_has_two_uploads_in_progress_at_most`, `a_person_sends_so_many_files_a_minute_and_only_where_they_may`, `what_is_wrong_is_limited_and_what_is_right_never_is`, `a_forged_forwarded_address_changes_nothing`, `past_the_bound_nothing_more_is_queued_for_the_store`, `an_application_makes_so_many_changes_a_minute`, `a_person_signs_in_ten_times_a_minute`, `a_person_signs_in_a_hundred_times_a_day`, `only_a_sign_in_that_is_accepted_for_the_person_counts`, `a_share_up_to_the_limit_is_taken_and_one_byte_more_is_refused_and_leaves_nothing`, `two_shares_at_once_do_not_pass_together`, `under_a_lowered_limit_what_is_no_larger_is_still_taken_and_nothing_is_deleted`, `a_file_there_is_no_room_for_is_storage_full_and_says_which_limit`, `short_of_space_sharing_is_refused_and_reading_goes_on` |
| The Khairan project, or anyone pretending to be it | Receives data, pushes code or configuration | The server never calls any project host (G9): no update check, no telemetry, no remote configuration. Updates are installed by the operator | `no_project_host_in_sources`, `only_the_outbound_crate_opens_connections`, `only_the_outbound_crate_depends_on_an_http_client`, `no_outbound_host_but_configured` |
| The supply chain | A dependency or base image is compromised | Few dependencies, each justified (`AGENTS.md`); lock files; advisory checks in CI; npm packages used at build time only, installed without install scripts; no base image (`FROM scratch`); a reproducible build and signed releases (`RELEASING.md`) | CI: `cargo deny`, `npm audit`, `.github/image-test.sh`, `scripts/tests/release.sh` |
| A misconfigured identity provider | Anyone in a large directory can sign in | Optional allowed groups; the administrator view shows who signed in | `a_sign_in_the_provider_or_the_configuration_refuses_goes_back_to_the_app` |
| Whoever administers the identity provider or its provisioning | Joins a group that holds a role, or signs in as someone else, and reads a project | None can prevent it: the directory says who people are. A role gained through a group is an event its project's owners see (section 9). Signing in as someone else looks like that person: only the provider's own log tells. Residual, said in `SECURITY.md` | `a_role_gained_changed_or_lost_through_a_group_is_an_event_of_the_project` |
| A computer whose clock is ahead | Shares a meeting that nothing can correct afterwards | A file dated more than 5 minutes after the server's clock is refused (`clock_ahead`, section 7) | `upload_rejects_future_exported_at`, `upload_rejects_a_clock_days_or_years_ahead` |

### The server, as seen from the app

A server can be compromised, misconfigured, or simply not the company's. This is what it could do to
a connected computer, and what the app does about it. The rules are in the
[contract](https://github.com/khairan-app/khairan/blob/main/docs/contracts.md#13-company-server); the
tests belong to the app repository, with the code they cover (its issues #1042 to #1044).

| The server… | The app | Test |
|---|---|---|
| answers with a file made to break its reader, or with another file than the one listed | Reads it as any `.khairan` file from outside, with the same bounds, after checking its SHA-256 and its share id | a file that is not the listed one, or is past a limit, changes nothing |
| lists nothing, to have everything deleted | Deletes only the copies it fetched from this server for this person. Never a meeting recorded on the computer, one opened from a file, or a local project | an empty manifest deletes the fetched copies only |
| says that an account is closed | The same, and only when both ids are those of the sign-in | another `server_id` or `person_id` deletes nothing |
| links someone else's meeting to the user's own (`same_as`) | Shows the link and merges nothing: a merge is the user's press | a link alone changes no local meeting |
| sends team settings | Applies them to the work space only, and they can only narrow. Never how long anything is kept, which would delete (#91) | settings that widen change nothing; a shorter retention deletes nothing |
| gives any name to an author or a project | Shows it as text, on one line, cut; never uses it as a path, nor as an instruction to an AI | a name with markup or a path shows as it is |
| shows a page that looks like the company's sign-in | Shows the host before it opens the browser, and accepts sign-in addresses on the configured origin only | a sign-in address elsewhere refuses the server |
| sends the app elsewhere (redirect, link in an answer) | Follows no redirect and opens no link | a redirect is an error |

Residual: a server in the wrong hands reads everything that was shared to it, can show false minutes
in its projects, and can take back the copies it gave, with what the user had merged from them into a
meeting of their own (D-029 of the app repository).

### Residual risks, stated in the documentation

They are in one place: [`SECURITY.md`](../SECURITY.md#what-stays-possible).

## 14. Order of work

**Decided** order; the steps inside each phase are a Proposal, each a small pull request.

**The first slice** (**decided**, #88) comes before the rest of phase 1, and is tried end to end with a
real build of the app: sign in, one project, share one meeting, receive it on a second computer, remove
the person and see their copy deleted. It holds the guarantees it goes through (G1 to G4, G6 to G9),
with their tests. What it leaves for later: groups (built since, section 6), moving a meeting, linking recordings (built since, section 7), team
settings, the web application.

1. **Server, sign-in, projects and roles, sharing, sync.** Contract of the API in the app
   repository (done); skeleton (configuration, storage, health check, no outbound call); OIDC sign-in and
   devices; projects and grants; upload with all checks and their tests; sync manifest; audit log;
   `SECURITY.md` and this threat model reviewed. Client side in the app repository: server
   settings, sign-in, share button, subscriptions, sync, deletion of revoked copies.
2. **Employee web view**: the web application's shell and design system (shared with the app), then
   its employee area: projects, meetings, search.
3. **Administration**: the administrator area of the web application, team settings distribution,
   policies. SCIM provisioning comes after the first version.
4. **AI on the server and agents' access**: MCP endpoint, the company's AI for questions.

## Open questions

For the maintainer. Each answer will be recorded here before the part it touches is built.

**Not decided by D-009**

1. **Packaging**: **answered on 2026-12-27**: one static binary for Linux (x86-64 and arm64), and a container
   image made from it. Both are published on GitHub, signed with the application's release key (section 12).
2. **Reusing the interface**: **answered on 2026-12-27**: the server has **its own screens**, in its own web
   application, with the app's style (section 11, D-031 of the app repository). The building blocks are a
   copy kept in this repository, not a published package.

**Licence and contributions**

3. **Licensor and `Required Notice`** (#15): **answered on 2026-12-27**: the licensor is **Amine Telli
   (Nakile Solutions)**, whose products the noncompete of PolyForm Shield protects. Nakile Solutions is a trade name and
   not a company, so the notice names the person too. `LICENSE` and `README.md` hold the line `Required Notice: Copyright
   2026 Amine Telli (Nakile Solutions) (https://khairan.app)`. No `Licensor Line of Business:` line is given.
4. **Outside contributions**: **answered on 2026-12-27**: none at first. Under PolyForm Shield, the licensor
   needs the right to publish a contribution under the same terms; how to give it is a question for the
   day contributions open.
5. **Reusing the app's code**: **answered on 2026-12-27**: a small stable `khairan-format` crate in the app
   repository (section 12).

**Architecture**

6. **Stack**: **answered on 2026-12-27**: Rust, `axum`, embedded SQLite, and a Svelte web application built to
   static files (section 12), with the JavaScript build chain that it brings.
7. **Database**: **answered on 2026-12-27**: SQLite in a data directory. High availability is not a goal of the
   first version.
8. **Without an identity provider**: **answered on 2026-12-27**: OIDC only, no password account.

**Rights and content**

9. **Administrator joining a project**: **answered on 2026-12-27**: allowed, logged and shown to the project's
   owners. No approval is asked.
10. **Creating projects**: **answered on 2026-12-26**: the company chooses between every member,
    the members of some groups and administrators only. The default is every member.
11. **Same meeting** (#23): **answered on 2026-12-27**: linked automatically when they overlap by at least half of
    the shorter one, only suggested below. Nothing is merged, and any of those who shared them can undo the
    link (section 7). Its details were **answered on 2027-01-02** (#47), and it is built.
12. **Owners and others' meetings**: **answered on 2026-12-27**: a project owner may remove a meeting someone
    else shared into their project, never change it, and it is logged (section 6, D-033 of the app
    repository).
13. **People who leave**: **answered on 2026-12-12**: their shared meetings stay in the projects, whose
    owners take over their management (D-028 of the app repository, section 6).
14. **Transcripts forbidden after the fact** (#26): **answered on 2026-12-27**: the server takes them out of the
    meetings already shared and keeps the rest. Everybody keeps their own on their computer (section 7).
15. **Audit log**: **answered on 2026-12-27**: readable by administrators, and by owners for their project. No
    IP address. Kept one year by default.
16. **Password-protected files**: **answered on 2026-12-26**: the server refuses them, since it cannot
    check them.
17. **Versions**: **answered on 2026-12-26**: only the current version of a meeting is kept. An update
    deletes the previous file and its index.
18. **Meetings merged locally** (app repository): when a person loses access, the app deletes the
    copies it fetched; what about content of a colleague's meeting merged into the person's own
    recording? **Answered on 2026-12-26**: it is deleted too, and the person's own recording stays
    whole (D-029 of the app repository).
19. **A meeting outside any project**: **answered on 2026-12-26**: every shared meeting belongs to a
    project.

**Sync**

20. **Rates**: **answered on 2026-12-26**: periodic fetch never under 30 minutes, the sync button at
    most once a minute.

**Repository**

21. **Private vulnerability reporting**: **done**. It is on for this repository, and the second
    channel in `SECURITY.md` is the address of the app repository, `contact@khairan.app`.
22. **`CLAUDE.md`**: **done** (#20): it imports `AGENTS.md`, as in the app repository.

**Later phases**

23. **The company's AI** (#77): **answered on 2026-12-27**: the OpenAI-compatible Chat Completions API, as
    planned for the app (section 10).

**Left open by the contract**

24. **Team settings of a project**: **answered on 2026-12-27**: none in the first version. The settings are the
    same for the whole company (section 8).
25. **A copy shared first** (#85): **answered on 2026-12-26**: several people may share the same file,
    each with their own entry (section 6).
26. **Erasure of a closed account** (#87): **answered on 2026-12-27**: an administrator may have the name and
    address replaced with « former member ». The ids stay, and the shared meetings do not change (section 6).
27. **A manifest that grows past its limits**: refusing a subscription does not stop subscribed
    projects from growing beyond 50,000 meetings in all. **Answered on 2026-12-27**: the sync stops, nothing is
    deleted, and the person reads that they have to unsubscribe from some projects (section 7).
28. **Deleting and archiving a project** (#112): **answered on 2026-12-27**: its owners do both, deletion is at
    once, and an administrator deletes a project only when no owner with an open account is left (section
    6).
29. **Invitations by e-mail** (#133): **answered on 2026-12-27**: none. People are added once they signed in
    (section 5).
30. **Several identity providers** (#109): **answered on 2026-12-27**: one for each server (section 5).
31. **Guests, and links that give access** (#113): **answered on 2026-12-27**: neither (section 1).
32. **Statistics about people** (#125): **answered on 2026-12-27**: none (sections 1 and 9).
33. **Notifications by e-mail** (#103): **answered on 2026-12-27**: none is sent (section 1).
34. **How long shared meetings stay** (#100): **answered on 2026-12-27**: until somebody removes them (section 4).
35. **A server that shortens retention** (#91): **answered on 2026-12-27**: it cannot. How long a computer keeps
    things is left out of what a server hands out (section 8).
36. **A shared meeting that changes on its author's computer** (#107): **answered on 2026-12-27**: the app offers to
    update or withdraw what was shared, and never does it alone (section 7).
37. **Colleagues' own AI agents** (#104): **answered on 2026-12-27**: they may read what is shared, and the app says
    it when sharing. A setting that forbids it comes later (section 10).
38. **The AI and the model behind a summary** (#123): **answered on 2026-12-27**: the app does not send them
    (section 4).
39. **Features the review proposed**, outside the scope of D-009: **accepted on 2026-12-27**: everything exported at
    once by the operator (#119), why a person has access (#129), a role with an end date (#128). A demonstration
    mode (#118) is for later, in a program of its own. The same day: « my trace » (#117, section 9). After the
    app's 2.0.0, with the app's side: a refusal explained before anything is sent (#114), and a vocabulary for
    each project (#116). **Declined**: words that block a share by its text (#120), projects listed for everybody
    with requests to join (#130) (section 1). Ticking one's own action (#115): **accepted for later**, once
    the app gives each action an identifier (section 11).
40. **Legal hold** (#127): **answered on 2026-12-27**: none (section 1).
41. **« My actions »** (#67): **answered on 2026-12-27**: the page stays in the scope (section 11).
42. **Whose name is in a meeting** (#102): **answered on 2026-12-27**: each person declares the names that are theirs,
    matched exactly. Nothing is guessed (section 4).
43. **Withdrawing from the pages** (#69): **answered on 2026-12-27**: a person may withdraw there what they shared.
    Sharing and updating stay in the app (section 11).
44. **Storage limits** (#108): **answered on 2026-12-27**: three, for a project, a person and the server, none set by
    default (section 4).
45. **SCIM** (#76): **answered on 2026-12-27**: not in the first version (section 5).
46. **An independent security review** (#93): **answered on 2026-12-27**: no paid audit before the first version. A
    pre-release comes first, « not for real data », with a call for review, and `SECURITY.md` says that no
    independent review took place (section 13). Like any release, it waits for the maintainer's agreement.

**What the threat review left** (#54), all **answered on 2026-12-27** and built (sections 4, 5 and 12)

47. **Consent at the app's sign-in**: the server asks for it. Once the provider said who the person is, a page of the
    server says that Khairan on a computer asks to sign in as them, and nothing is given before they press « Autoriser ».
    Another program of the computer can then no longer sign in through the browser's session unseen.
48. **An event for `backup`**: yes, as for `export-all`: without its event, no backup
    (section 4).
49. **Sign-ins of one person**: limited for the person too, and no longer by address only.
50. **A declared proxy is the only way in**: with addresses in `[reverse_proxy]`, a connection from another address is
    refused instead of being served in plain HTTP. The health check of the computer itself goes on
    (section 12).
51. **A configuration that others can change**: the server refuses to start when a group can write to its
    configuration, its secret or its authority file, or when others can write to the folders above them, and says what to change
    (section 12).
