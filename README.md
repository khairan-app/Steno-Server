# khairan-server

Self-hosted team server for [Khairan](https://github.com/khairan-app/khairan): share meetings and
projects inside your company, with your own sign-in and access rights. Audio never leaves each
computer, and nothing goes through us.

> **Status: nothing to install yet.** This repository holds the architecture
> ([`docs/design.md`](docs/design.md)) and the start of the first slice (its section 14): the server
> starts from its [configuration](docs/khairan-server.example.toml)
> (`khairan-server serve --config <file>`), signs the app and a browser in with the company's
> identity provider, answers the app's reads, has web pages for projects, their members and its
> administration, and can be backed up and restored. It takes a shared meeting or a whole project through its API, but
> the app cannot send one yet.
> [`docs/operating.md`](docs/operating.md) says how to install and run it, and
> [`docs/data-protection.md`](docs/data-protection.md) what personal data it then holds.

## What it is

Khairan is a local meeting assistant (macOS and Linux, Windows in preview): it transcribes on the
computer, writes summaries with the user's AI agent or a local model, and needs no server and no
account. Its code is in [`khairan-app/khairan`](https://github.com/khairan-app/khairan), under
the MIT licence.

khairan-server is the server **a company hosts itself**, on its own infrastructure, so that its
employees can share meetings and projects with each other. The Khairan project hosts nothing,
receives nothing and collects no telemetry: the app talks directly to the company's server, at
the address set on each computer.

Intended scope (decision D-009 of the app repository, `docs/decisions.md`):

- sign-in through the company's identity provider (SSO);
- teams, read and write rights on projects, adding and removing people;
- subscribing to projects, with a periodic fetch (every 30 minutes or more) and a sync button;
- the company's own AI, limited to what each person may read;
- a web interface for employees (read, search, ask) and for administrators.

It is a store of `.khairan` files with sign-in and rights, not a real-time sync service.

## What it guarantees

These come from the maintainer's decision and are not up for trade-offs in this repository:

- **Audio never goes to the server.** Capture, transcription and kept audio stay on the computer.
  Only text is shared.
- **Nothing is sent without the user's action.** The app sends a meeting or a project when the
  user presses a button. The user's AI agent still only reads.
- **Confidential meetings and projects are never sent**, and neither is an aside.
- **The transcript is sent only when the user ticks it**; by default the app sends the summary,
  the decisions and the actions. An administrator can forbid transcripts altogether.
- **The company's AI never gets a confidential meeting**: only the local model on the computer
  may summarize one.
- **Managing rights gives no access to content.** An administrator reads a project only as one of
  its members, and the server logs who read or shared what.
- **Removal is enforced.** When a person is removed from a project, the server stops serving it to
  them, and the app deletes the copies it fetched at the next sync. This does not undo an export
  or a copy made before the removal.
- **The server never calls the Khairan project**: no telemetry, no update check, no licence check.
- **Khairan keeps working without any server and without an account.** Connecting to one is a
  choice.

Each guarantee gets an automated test when it is implemented ([`AGENTS.md`](AGENTS.md)).

## What it will not do

- **Follow employees**: no statistic, ranking or activity report about a person. The audit log is for
  security, and for answering who read a meeting.
- **Open to people outside the company's directory**: no guest account, and no link that shows a
  meeting without signing in.
- **Send e-mail or notifications**: what is new shows in the app and on the server's pages.
- **Delete shared meetings by itself**: each stays until the person who shared it, or an owner of the
  project, removes it.
- **Work with several identity providers**, in the first version: one server, one company directory.

## Leaving

What the server stores are `.khairan` files, written again from what it read of those the app sent, and the MIT app
opens them without any server. Whoever runs the server gets them all with one command, beside a running server
or not:

```sh
khairan-server export-all <new folder> --config <file>
```

**What you get**: one folder per project, `projects/<project id>/`, holding one `.khairan` file for
each shared meeting, `project.khairan` when an owner shared the project whole, and `export.json`, which says for each project its name, who was in it with which
role, and who shared each meeting and when.

**How to open them, with the app alone**
([its guide](https://github.com/khairan-app/khairan/blob/main/docs/guide/projects-and-sharing.md)):

- **One meeting**: double-click the file (macOS and Linux), or in the app, Meetings → « Import » →
  « A Khairan file (.khairan, .zip)… ». The app offers a new meeting, in a project or not, or to merge
  it with one of yours.
- **A project**: open its `project.khairan` the same way. The app offers to create the project, with its context and its
  settings and without a meeting.
- **Many at once**: compress the files into a `.zip`, for instance those of one project's folder, and
  open it the same way. The window lists every meeting it holds, marks those already there, and imports
  the new ones in one click, into one project of your choice or none. The app takes at most 500 files
  and 32 MB in one `.zip`: split a larger folder into several. Double-clicking a `.zip` opens the
  system's archive tool, not the app.

**What does not come with it**: the projects that nobody shared whole (create them in the app: their names are in
`export.json`), who could read what (`export.json` is a file to read, for people and scripts, not one
to import), the audit log (`khairan-server audit export` prints it), sign-ins and devices. The app
rebuilds its own search index as it imports.

## Planned architecture

> **A proposal, not a decision.** The drawing follows [`docs/design.md`](docs/design.md), with the
> stack proposed in [pull request #2](https://github.com/khairan-app/khairan-server/pull/2), and the
> issues of this repository. It says, part by part, what the maintainer decided, what is proposed
> and what is still open. It dates from 2026-12-12: what was decided since, the stack, the packaging,
> the sign-in and the audit log among others, is in the design, which is right where they differ.

[![Planned architecture of khairan-server, in five levels: people and their tools, transport, the server as one process, the company's infrastructure, delivery and guarantees](docs/architecture.svg)](docs/architecture.svg)

The drawing itself, to edit in Excalidraw, is
[`docs/architecture.excalidraw`](docs/architecture.excalidraw).

## Licence

Required Notice: Copyright 2026 Amine Telli (Nakile Solutions) (https://khairan.app)

khairan-server is published under the [PolyForm Shield License 1.0.0](LICENSE). The code is public,
but this is **not an open source licence**. In short, and the [licence text](LICENSE) is what
counts:

- you may use, host, study and change the server, including inside your company, free of charge;
- you may not use it to provide a product that competes with it or with Khairan.

The server is not sold: there is no licence key and no paid edition. The licence only prevents
someone else from selling it.

The Khairan app stays under MIT and never depends on this repository's code. This repository may
reuse MIT code from the app, keeping its notice: the parts of the app's style that the web
application copies are in [`web/src/from-app/`](web/src/from-app/), and how the app compares titles in
[`from_app.rs`](crates/khairan-server/src/from_app.rs). Both stay under MIT.

## Building

`cargo build` and `cargo test` need no Node.js: a debug build without the web pages says so on the
pages. A release build holds them and fails without them, so build them first:

```bash
cd web && npm ci && npm run build && cd .. && cargo build --release
```

How a release is built, signed and published: [`RELEASING.md`](RELEASING.md).

## Support

There is **no guaranteed support and no guaranteed time to fix** anything, security issues
included. The project is maintained on a best-effort basis. Companies that host the server are
responsible for operating it: TLS, backups, updates, identity provider configuration.

## Security

Please report vulnerabilities privately: see [`SECURITY.md`](SECURITY.md).

## Contributing

Read [`AGENTS.md`](AGENTS.md) first: it holds the rules for people and coding agents working on
this repository. Pull requests are reviewed and merged by the maintainer.

**Outside contributions of code are not accepted for now**: under PolyForm Shield, the licensor would
need the right to publish them under the same terms, and how to give it is not settled. Issues are
welcome.
