# Security

khairan-server holds the meetings a company's employees share with each other: summaries,
decisions, actions and, when allowed, transcripts. It is a network service with authentication,
so its security comes before its features. Please report any vulnerability responsibly.

## Reporting a vulnerability

- **Do not disclose** the vulnerability in a public issue, discussion or pull request.
- Use GitHub's private reporting (the repository's **Security → Report a vulnerability** tab), or
  write to **contact@khairan.app** with the subject "Khairan server security".
- Describe the vulnerability, the version or commit, the steps to reproduce it, and its impact.
  Use made-up data only: never send real meeting content, real names or real tokens.

There is **no guaranteed support and no guaranteed time to acknowledge or fix** a report. The
project is maintained on a best-effort basis. You will be credited in the release notes if you
wish.

## Supported versions

None: there is no release yet. This section will say which versions receive
security fixes once a first version is published.

## No independent review

**Nobody outside the project has reviewed this server.** It was read against its threat model by those who
write it, AI agents included, on 2026-12-27, for the parts that are built (Security model, below). Before the first version, a
pre-release will be published with a call for review: it will not be for real data. If you review
it, or a part of it, write to the address above: this section will say what was reviewed, and when.

## Checking what you install

A release is signed with the release key of the Khairan application, which never goes to GitHub:
`SHA256SUMS` lists every file and the digest of the image, under the signature namespace
`khairan-server-release`. Check it before installing
([`docs/operating.md`](docs/operating.md#check-what-you-download)). An image that no signed
`SHA256SUMS` lists is not a release.

## Knowing that a fix exists

The server never calls the project, so **it cannot tell you that it is out of date, and the project
cannot tell you either**. Watching for fixes is the operator's job, once there are releases:

- on GitHub, this repository's **Watch → Custom → Releases** and **Security alerts**;
- or, without an account, the feed of its releases
  (`https://github.com/khairan-app/khairan-server/releases.atom`) and its
  [security advisories](https://github.com/khairan-app/khairan-server/security/advisories).

The project sends no notification of any kind. `khairan-server version` and the administration pages
give the date of the sources a server was built from, and `version.old_after_days` has those pages
say so when that date is far back: it says nothing of whether a fix exists.

## Security model

The full threat model is in [`docs/design.md`](docs/design.md#threat-model). It must be reviewed,
and this section completed, before any first release. In short, as built today: **the MCP endpoint
and the company's AI are not built**. What is said of them here is the design, and nothing holds it yet. Meetings and
whole projects are shared, updated and moved through the API, which the app cannot do yet.

### What never reaches the server

- **Audio.** Capture, transcription and kept audio stay on each computer. The server accepts only
  the text entries of a `.khairan` file and refuses anything else. It keeps a file that it writes again from the text it
  read, never the bytes it received. It does not recognise sound that somebody wrote as text (below).
- **Confidential meetings and projects, and asides.** The app never sends them; the server also
  refuses what it can recognise as confidential (a confidential project template, a title with an
  excluded word of the team settings).
- **Transcripts that were not ticked.** The app sends the summary, the decisions and the actions by
  default; the transcript only when the user ticks it, and never when an administrator forbids it
  (the server then refuses it too). It knows the sentences, the
  notes, the chapters and the speakers; a summary or a decision that quotes the meeting is not told apart.

### Who can read what

- People sign in through the company's identity provider. The server keeps no passwords.
- Before the app gets anything, a page of the server asks the person whether Khairan on their computer
  may sign in as them. One person signs in ten times a minute and a hundred times a day at most.
- A browser's session ends after two hours without a request and twelve in any case. Give the server
  a host name of its own: another service on the same name, on another port, could replace the cookie.
- While somebody uses the server, it asks the provider about them again every 15 minutes: one who was
  removed, or left the allowed groups, is signed out then. When the provider does not answer, or gave
  nothing to ask with, its last word holds for a day at most. Closing the account stops them at once.
  An administrator can open a closed account again: the person then signs in
  anew, with the roles that were not removed meanwhile and no device or session from before.
- On a closed account, an administrator can withdraw everything the person shared, and erase their
  name and address: a keyed digest of who they were at the provider remains, so that they stay
  refused. Neither can be undone. Their name stays where somebody wrote it: in a meeting that is left, in
  the name of a project, or in its template, whoever sent it, until an owner sends another or the project
  is deleted.
- A person reads a project only as one of its members (reader, contributor or owner). Being an
  administrator of the server gives **no access to content**.
- A project's owners remove what others shared into it, never change it, and they archive or delete
  it. They alone set its template, whose context goes to the AI of everybody who subscribes. An administrator deletes only a project that no owner with an open account is left to delete, but
  can close the owners' accounts or take their role away first: the audit log holds each step.
- Every read and every share is written to an audit log (who, what, when, through which
  interface), with ids only and no IP address. Its events are chained by hashes, which shows a
  change, a removal or a cut end, but not a log rewritten whole by someone with access to the host:
  export it to your own log system if that matters.
  Administrators read it, and a project's owners what it says of their project. Each person reads
  what they did and what is about them, and who received what they shared. What somebody else did
  can be asked for by an administrator only, and the request is itself in the log; nothing counts or
  ranks people. Reading in the log that a meeting exists gives no way to its content.
- The server's own log holds ids, rule names, counts, durations and statuses, never a title, a name,
  an address of a person, a searched text or a token. Metrics are off by default; when on they are
  served on a port of their own with no sign-in (loopback unless you write another address), and no
  label names a person, a project or a meeting. `/readyz` answers yes or no to anybody.
- When a person is removed from a project, the server stops serving it to them at once, and the app
  deletes the copies it fetched at the next sync. **This does not undo an export or a copy made
  before the removal**: once someone has read a meeting, the server cannot take it back.

### Abuse

Sizes and times are bounded before anything is read, and what a person or a device may ask is counted
(`docs/design.md`, section 12). What reads a shared file is fuzzed: shortly when it changes, for longer every week
(section 7 there). Only the sign-in counts client addresses, so that a company behind
one is not stopped. The server does not bound the connections of one machine: a proxy or a firewall
does, if that matters.

### What leaves the server, and to whom

- **Never to the Khairan project.** The server makes no call to the project: no telemetry, no update
  check, no licence check.
- To the company's **identity provider**, to sign people in: the only hosts reached are the
  issuer's and those the operator lists, over HTTPS with the certificate always checked, without
  redirect or proxy.
- To the company's **own AI**, when the operator configures one, with only what the asking person
  may read. A confidential meeting never reaches the server, so it never reaches that AI.
- To each member's computer, for the projects they subscribed to. **Their own AI agent may then read what
  colleagues shared**, as it reads their own meetings: the agent they chose, a cloud service included. The
  app says it to whoever shares a meeting. Nothing on the server forbids it yet.

### The pages in a browser

The web application is served by the server from its own binary, under a Content Security Policy
that allows its own origin only: no inline script or style, no `eval`, no frame, no other host. The
browser is told that the pages use no camera, microphone or screen capture. The browser keeps the
language and theme a person chose, and nothing else: what the pages read, and the token a change
needs, stay in memory. Names come from outside and are shown as text only.

### What the operator is responsible for

What personal data the server holds, for how long and how it is erased is in
[`docs/data-protection.md`](docs/data-protection.md).

The company that hosts the server is responsible for the host, its disk encryption and backups,
TLS in front of the server or its certificate, the identity provider's configuration, who can write
the configuration file, and applying updates. In particular:

- **Behind a proxy**, the server listens in plain HTTP. Declare the proxy's addresses: it then closes a
  connection from any other, and this computer gets the health routes only. Without them it serves
  whoever reaches that port, and every client shares the sign-in limit of one. In both cases what
  passes between the proxy and the server is in clear: keep that network yours.
- **The metrics port** asks for no sign-in: keep it where only your monitoring reaches it.
- **The configuration, the client secret, `identity_provider.ca_file` and the folders that hold them**
  must be writable by you alone. The server does not start when a group or others can write to the
  configuration or the authority file, or others to a folder above any of the three.
- **Restore only your own backups.** The server refuses a damaged or altered one; a backup made to pass
  is taken whole, with its roles and its key.

The server keeps the provider's refresh token of each device and browser, encrypted with
`directory.key`, which no backup holds. They are of use to someone who also has the client secret.

**A backup holds every shared meeting**, the names of the people and who may read what, and the key
that signs the server's tokens; it holds no token nor the hash of one, so it signs nobody in. Protect
it as the data directory itself (`docs/design.md`, section 4, says what a stolen one gives). Restoring
one brings back the access and the meetings of its date: the project owners have to look.

**`khairan-server export-all` writes everything that was shared into a folder**, readable without any
server or sign-in, with the names and addresses of the people and their roles; no token, key or
sign-in. It is run on the host, the web application has no button for it, and the audit log says it
was run. Protect the folder as a backup.

Anyone with administrative access to the host or its database can read the stored meetings: the
"administrators have no access to content" guarantee is about the server's administrator role, not
about the people who run the machine.

**Whoever administers the identity provider can open any project**: they decide who is in the groups
that hold a role, and who a person is. So does whoever can put people in such a group, whatever else they
administer. A role gained through a group is shown to the project's owners, in its history and its log;
signing in as someone else shows only in the provider's own log. Choose who administers a group that
holds a role with as much care as who is in it. The server keeps only the groups an administrator chose,
and nothing of the others a person is in.

### What stays possible

The residual risks, in one place. Nothing in the server prevents these.

- A person who could read a meeting can keep what they read or exported; removal does not undo it.
- The operator of the host can read everything stored, and someone with root on it can rewrite the
  audit log whole.
- Whoever administers the identity provider can open any project (above). Through a group, the
  project's owners see it; signing in as someone else shows only in the provider's own log.
- When the provider cannot be reached, or gave nothing to ask with, somebody it removed goes on
  reading for a day at most. Signing out of the server does not sign out of the provider.
- The server asks the person before it lets the app sign in, but cannot tell the Khairan app from
  another program of their computer: whoever presses « Autoriser » on a request they did not make gives
  that program a token of theirs, and a program that runs as them can drive their browser or take what
  the app keeps. The computer then shows in the person's list, and the sign-in in the log.
- Whoever sees the address a sign-in returns to can spend its code first and make it fail; they get
  nothing from it.
- Cookies do not separate ports: a hostile service on the same host name can replace the session.
- Whoever may create a project manages one, and so can search the directory: a few thousand names a
  day, within the bounds of `docs/design.md`, section 6.
- An administrator can join a project (it shows to its owners), remove its owners, or close their
  accounts and then delete it. The log holds each step.
- `backup` and `export-all` each write their event in the log before anything leaves. Somebody with
  root on the host can copy the data directory without either, and leave no trace.
- A backup holds every shared meeting.
- A person who forges a file, without the app, can write other data, sound included, as text in a field the server
  knows. Tens of megabytes fit. What they hide elsewhere in the file is not kept (`docs/design.md`, section 7).
- An owner of a project writes, in its template, a context that the app gives to the AI of whoever subscribes. The app shows
  it first; the server does not judge it.
- A person who may share can send files made to be slow to read: the others then wait to share, a few seconds at a time
  and for 30 s or so in ten minutes (`docs/design.md`, section 12). Several people add up. Reading and syncing go on.
- A person who may share can give a meeting false times, and have it linked to others of the project as the same one,
  100 at most. No file changes. Anyone who shared one of the two undoes it, and the server does not link them again. One
  of those who shared them still can, by hand, or by withdrawing theirs and sharing it again: it is then a new one, and
  the server compares it as such. A project made for it makes everybody wait 0.9 s each time, more on a busy machine, and
  one person writes up to 218,000 events a day in the log this way, about 150 MB (`docs/design.md`, section 4).
- One person alone cannot undo the link between the meetings of two others, nor take its place. Four together can, with
  meetings of false times: the server then only suggests the true one, and who shared either links them by hand
  (`docs/design.md`, section 7).
- A member of a group that can write to a folder above the configuration, the client secret or the
  authority file can put another file in its place: the server does not refuse such a folder.
- Inside a container, the server cannot see who may write to a folder on the host: a read-only mount of
  a host folder that everybody can write to passes. Check it on the host
  ([`docs/operating.md`](docs/operating.md#who-can-write-the-configuration)).
- Connections held from one machine are not bounded, and requests to the app's or the pages' routes with a credential that opens nothing
  are not counted for anybody.
- The time the server takes to refuse has not been measured: it may tell two refusals apart.
- The project cannot tell a company that its version has a known vulnerability: the operator watches
  for it.
- A meeting shared, then made confidential on its author's computer, stays readable on the server until
  its author withdraws it.
- The AI agents that a project's members chose may read what is shared there.
- The server cannot recognise every confidential meeting: it relies on the app for those that are
  confidential by the user's choice.
- A server in the wrong hands can show false minutes and take back the copies it gave (below).

### If the server is in the wrong hands

It can read everything that was shared to it, show false minutes in its projects and take back the
copies it gave, with what a person had merged from them into a meeting of their own. It can do nothing
else to a meeting recorded on a computer, and receives nothing that a person did not choose to share.
