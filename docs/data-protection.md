# Personal data on a khairan-server

For whoever answers for personal data in the company that hosts the server. Orbis and
`orbis.example` are made up.

**This page informs. It is not legal advice.** Orbis hosts the server and decides what it is used
for: what the law asks of it is for Orbis to find out. The Khairan project hosts nothing, receives
nothing and cannot see what the server holds.

It describes what the server does **today**. There is no release yet, and **the app cannot send a
meeting or a project to the server, move one, or remove one, yet**: what is said of shared meetings is how the server
takes, keeps, serves and removes one.

## What is stored

Everything is in the server's data directory, on a disk Orbis runs. **Anybody with root on that
host, or with a backup, can read all of it**, meetings included: encrypting the disk is Orbis's job.

| Data | What exactly | Who sees it through the server | How long | How it goes |
|---|---|---|---|---|
| People | For each person who signed in once: the name and e-mail address the identity provider gave, updated at each sign-in; the provider's address and the person's id there; whether they administer or may create projects; when the directory last said which groups they are in; when their account was closed | Administrators see the name, address, role, projects, chosen groups and day of the last sign-in of everybody. Members of a project see each other's names. An owner or administrator adding somebody to a project finds them by name or address | **For ever**: nothing deletes a person. An administrator can erase the name and address of a closed account | « Effacer son nom… » on the « Personnes » page: see [below](#a-request-for-erasure) |
| Devices and browser sign-ins | Per computer: « Khairan (macOS) » or « Khairan (Linux) », never the computer's name, when it first and last connected, when it was signed out. Per browser: when it signed in and was last used. For both, when the identity provider was last asked about the person and last answered. Only hashes of the keys that open them | The person, in « Mon compte ». Administrators see how many of each are signed in, never a list, a name or a time of use, and can sign them all out | A browser's sign-in ends after 2 hours unused and 12 hours at most, and is removed at a later sign-in. A computer's record is kept as long as its person | Signing out, or closing the account. A computer's record stays |
| The identity provider's refresh tokens | One for each computer and each browser signed in, when the provider gives one, encrypted with the key `directory.key` kept beside the database | Nobody through the server, which only sends it back to the provider. Whoever has the host has the key too | As long as its sign-in | Deleted with the device or the session. In no backup |
| Projects and roles | A project's name, who created it and when; who has which role, given by whom and when, and until when if it was given an end; who subscribed to it | Its members; administrators | Until removed, or until the end it was given | Removing the person from the project; its end; deleting the project |
| Groups of the directory | Only those an administrator chose: the value the provider sends and a name; who of those who signed in is in each; their roles on projects. **Nothing of a person's other groups** | Administrators see the groups, and on « Personnes » which of them each person is in; a project's owners and members see a group that has a role there, and who of it is known | A membership until the provider says otherwise at a sign-in or when asked again | Leaving the group at the provider; an administrator taking the group off the list |
| Shared meetings | What the server read of the file the app sent, written again: summary, decisions, actions, and the transcript only when its sender ticked it. So the names and words of the people in the meeting, **members or not, of Orbis or not**, and the sender's name that the app wrote in the file. Beside it: who shared it, into which project, when the meeting started and ended, the size of the file, and which other shared meetings are the same one or were said not to be: the second stays when one of the two moves to another project, until one of them is removed. When the operator set a storage limit, what one person's meetings take is shown **to that person alone**, and what a project's take to its contributors, its owners and the administrators | The members of the project. **An administrator who is not a member does not** | Until removed: nothing deletes one by itself | The person who shared it removes it in the app or under « Mon compte »; an owner of the project removes it in the app; the project is deleted; or an administrator withdraws everything a closed account shared |
| Templates of projects | For a project that an owner shared whole: its name, its **base context**, a free text that may name people, and its settings in the app, with the sender's name that the app wrote in the file, and its date. One version: the last an owner sent | The members of the project, whose apps give the context to the AI each of them chose. **An administrator who is not a member does not** | Until the project is deleted | An owner sends another, or deletes the project. **Nothing removes it alone** |
| Audit log | See [below](#the-audit-log) | Administrators; a project's owners for their project; each person for what they did and what is about them; who shared a meeting for that meeting | One year unless Orbis sets otherwise | With age only |
| The server's own log lines | Route names, counts, durations, statuses; the id of a person or of a computer when they go past a limit (one line a window). No name, address of a person, title or token. A visitor's IP address is held in memory to limit sign-in attempts and is not written; how often a person signed in is counted in memory too, a day at most, under a digest of who they are at the provider | Whoever reads the host's logs | As the host keeps them: the server keeps no file | By the host's log rotation |
| Backups | A copy of the database and the shared files at a date, without sign-ins. The audit log says that a backup was made, not where it went | Whoever can read the backup | Until Orbis deletes it | Delete the folder |
| Exports | What `khairan-server export-all` wrote: every shared meeting, the template of each project that has one, and `export.json` with the projects, the names and addresses of their members and of who shared each meeting (« former member » and no address once erased), their roles and whether their account is closed, and which meetings are linked as the same one. The audit log says that an export was made, not where it went | Whoever can read the folder: no sign-in protects it | Until Orbis deletes it | Delete the folder |
| Copy made before an update | The database as it was, without sign-ins | Whoever can read the data directory | 30 days | By itself |

What a reverse proxy in front of the server logs, IP addresses often included, is the proxy's and
Orbis's, not the server's.

## Never stored

- **Sound.** Recording and transcription stay on each computer; the server takes text only. Somebody who makes a file by
  hand could still write sound as text, which nothing tells from a summary.
- **Confidential meetings and projects**: the app does not send them, and the server refuses a title that holds a word
  the company excludes. It cannot know the others.
- **A meeting that the server refused**: nothing of it is kept, and the log says only which rule refused it.
- **Passwords**: people sign in at the identity provider. What the server keeps of it is a refresh
  token (see the table), never the password.
- **The titles of meetings, outside the shared file itself**: neither the database nor the log holds
  one, so the log of who read what says no title.
- **IP addresses in the audit log.**
- **Which AI wrote a summary**: the app leaves it out of the files it sends, and the server shows it nowhere.

## The audit log

It holds who did what and when: sign-ins and sign-outs, devices signed out, sign-ins ended because
the identity provider no longer vouched for the person (`sign_in_ended`), projects and roles (the end given to
a role, its change and its passing),
groups chosen, renamed or removed, roles given to a group and gained or lost through one,
meetings shared, updated, moved or removed, two meetings linked as the same one or told apart, **each meeting received by somebody's app**, templates of projects sent or
received, accounts closed
and reopened, names erased, the administrator role given or taken, restores, backups and exports of everything by the operator,
downloads of the log, and an administrator's request for everything one person did. It holds ids only: the names are looked up
when a page is read.

- It is kept **one year**, unless `[audit_log] retention_days` in the configuration says otherwise (one
  day at least). Older events are deleted every day.
- **Administrators** read and download all of it. **A project's owners** read what concerns their
  project: who received which meeting, among it.
- **Each person** reads and downloads, under « Mon compte », what they did and what the log says about
  them, an administrator's request for it included. A project or group they no longer see is not named.
- **Whoever shared a meeting** sees who received it, when and through what, by name, also after they
  left the project or withdrew it. Not a count, and nothing about who did not receive it.
- **Nothing counts, ranks or compares people.** It is there for security and to answer who read a
  meeting. A downloaded file can be turned into anything outside the server: that is Orbis's
  responsibility.
- An administrator can ask for everything one person did, for an account thought compromised.
  **That request is itself written in the log**, with who asked and about whom.
- Events cannot be edited or removed one by one: each is chained to the one before.

**In many countries an employer must declare a log like this, limit how long it is kept, and tell
employees about it**, sometimes their representatives too. Find out before opening the server to
people. The pages show each person a short notice of what is logged at their first sign-in, and
under « Mon compte »; it does not replace what Orbis has to tell them.

## What the « Personnes » page says of a person

Name and address, role, the projects they read and why, the chosen groups they are in, how many
computers and browsers are signed in now, and the day of their last sign-in (in UTC, from the audit
log, so kept as long as it is). No hour and no last use: the page is not there to watch when people
work. The audit log, which administrators also read, does hold the time of each sign-in. A closed
account shows no computer, browser or group.

## A request for access

| To find | Where |
|---|---|
| The person's record | The « Personnes » page of the administration, or `khairan-server admin list` |
| Their projects and roles, and why they have them | « Projets lisibles » on their line of « Personnes »; the person sees the same under « Mon compte » |
| What they did, and what is about them | The person reads and downloads it under « Mon compte ». An administrator can ask for what they did on the « Journal » page, « Ses actions » on their line: that request is logged |
| Who received what they shared | Under « Mon compte », for the person |
| Every event that names them, done by them or about them | `khairan-server audit export`, or the download on the « Journal » page: search the file for their id |
| Their devices and browsers | Only they see the list, under « Mon compte ». Administrators see how many are signed in, on « Personnes » |

**Not there**: a single export of everything about one person, and a search for their name **inside
meetings and templates**. A person named in one that somebody else shared can only be found by a member of that
project reading it.

## A request for erasure

| What can be done | How |
|---|---|
| Stop all access | Close the account, on the « Personnes » page. It also ends their sign-ins |
| Take them out of a project | The project's page; a role that comes from a group ends at the identity provider, or with the group's role |
| Remove a meeting they shared, or that names them | The person who shared it, from the app or under « Mon compte » (« Ce que vous avez partagé »), while they read its project; an owner of its project, from the app. **No page removes somebody else's meeting, and an administrator cannot remove one meeting** |
| Withdraw everything they shared | Once the account is closed: « Retirer tout ce que cette personne a partagé… » on the « Personnes » page. Every project, archived ones included; the files go at once, the copies at each app's next sync; each meeting is an event its project's owners see. The administrator is told how many meetings in how many projects, never a title. **The template of a project stays**, whoever sent it, until an owner sends another or the project is deleted |
| Erase their name and address | Once the account is closed: « Effacer son nom… » on the same line. See below |
| Remove a whole project | An owner; an administrator only once no owner is left |
| Correct a name or address | At the identity provider: the server takes it at the next sign-in |

### Erasing a name

An administrator, on a **closed** account only. It cannot be undone, and the account can never be
opened again.

- **Goes**: the name, the address, the identity provider's address and the person's id there, the names
  of their computers, their roles, groups and subscriptions. A project they alone owned is left without
  an owner. The server writes « ancien membre » (« former member ») wherever it wrote the name: pages,
  log, project histories, `admin list`, exports; the app is told no name.
- **Stays**: the server's own id of the person and of their devices, what the audit log says by id, and
  a keyed digest of the provider's address and id, made with `token.key`. It is what keeps the account
  closed: a sign-in of the same person at the provider is refused, and does not make a new person.
  Whoever holds `token.key` and guesses an id at the provider can tell that it is theirs.
- **Not reached**, whoever wrote it: a name inside a meeting (withdraw it, or have its sender correct it), in the name of
  a project (have an owner or an administrator rename it) or in its template (have an owner send another, or the project
  deleted). The file of a meeting or of a template also holds a sender's name, as written in the app, which may not be
  that of the person who shared it, and an export made later holds these files.
  Nor are backups and exports made before, and the copy made before an update, for 30 days.

**What cannot be done**:

- **Delete a person's record**, or erase the name of an open account. A wrong name or address is
  corrected at the identity provider.
- **Erase somebody from the audit log.** It holds ids, never a name. Events leave with age. Lowering
  `retention_days` removes old events of everybody, at the next daily pass.
- **Keep a meeting that somebody removes**, during a dispute for instance: there is no legal hold. Only a
  backup made before holds it: keep one, under Orbis's own responsibility.
- **Change a shared meeting on the server**, to take one sentence or name out. Its sender shares a
  corrected version, or it is removed whole.

Editing the database by hand is not supported: it can break the log's chain and the server.

## After a person leaves

Somebody removed at the identity provider, or taken out of the allowed groups, is **not** served for
as long as a sign-in may last (`access.sign_in_days`): while they use the server, it asks the
provider about them again every 15 minutes, and signs them out when it says no. When the provider
does not answer, or gave nothing to ask with, its last word holds for **a day at most**. **Closing
their account stops them at once.** It also has the app delete the copies it fetched, which a
sign-in ended by the provider does not.

A role that comes from a group of the directory is not removed on the project's page: it ends at the
directory, when the person leaves the group and the server learns it, or with the group's role in the
project. Closing the account stops it like any other.

A closed account keeps its name, address, roles, the chosen groups they were in and devices' records, so that it can be
reopened and the log still says who it was. The meetings they shared stay in their projects, for the
members, with their name, until an owner removes them or an administrator withdraws them all. **An owner of
the project may also update them, or move them to another project where that owner contributes: the members of
that project then read them**, and those of the first do not any more. The log says who moved each. The name
and what they shared can then go: see [a request for erasure](#a-request-for-erasure).

## What removing does not reach

- **What an AI agent already read.** Each member's own agent, a cloud service included, may read the meetings
  of their projects as it reads their own. The app says so to whoever shares one.
- **The copies on computers.** The app deletes its copy of a removed meeting, or of a project the
  person was taken out of, at its next sync. A computer that no longer reaches the server, or that
  signed out before, keeps it. An export made before is not undone.
- **The project that the app made from a template.** With the first copies it fetches, the app of a member creates a
  project on their computer, with the context of the template. That project is theirs: it stays there, context
  included, when an owner sends another template, when the project is deleted from the server, and when the
  member leaves it.
- **Backups and exports**, made before: they still hold what was removed. The server deletes none.
  Decide how long Orbis keeps them.
- **A restore** brings back what the backup held: meetings and projects removed since, roles taken
  away, accounts closed since, names erased since. Close, remove and erase them again.
- **The copy made before an update**, for 30 days.
- **The disk**: a removed file is unlinked, not overwritten. What is removed from the database is
  overwritten with zeros, but the disk may keep old blocks (an SSD, a snapshot of the volume).
