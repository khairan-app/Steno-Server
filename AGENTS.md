# Guidelines for coding agents

This file is for AI coding agents (Claude Code, Codex, Gemini CLI, OpenCode…) and for the people
working on khairan-server. Read it in full before changing anything. `CLAUDE.md` imports it: edit this
file, not that one.

## The project in brief

Khairan is a local meeting assistant (macOS and Linux, Windows in preview). It transcribes on the
computer, writes summaries with the user's AI agent or a local model, and depends on no server and
no account. Its code is in `khairan-app/khairan` (MIT), called "the app repository" below.

khairan-server is the server a company hosts **itself** so that its employees can share meetings and
projects. The Khairan project hosts nothing: no data ever goes through it.

The rules below come from decision **D-009** of the app repository (`docs/decisions.md`), taken by
the maintainer on 2026-12-11 and 2026-12-12. Read it before relying on anything else.

Where things are:

- `README.md`: what the server is, its guarantees, its licence;
- `docs/design.md`: the architecture, the threat model and the open questions;
- `SECURITY.md`: how to report a vulnerability, and the security model;
- `LICENSE`: the licensor's `Required Notice:` line, then PolyForm Shield 1.0.0, exact text;
- `RELEASING.md`, `scripts/`, `release-signers`: preparing and signing a release (`sh scripts/tests/release.sh`
  and its two neighbours test them);
- `docs/operating.md`: installing and running it; `Dockerfile`, `deploy/` (the Compose example) and
  `.github/image-test.sh`, which CI runs against them;
- `crates/khairan-server`: the binary an operator starts. Each part comes with the pull request that
  needs it, a crate of its own only when another crate must not see what it holds;
- `crates/khairan-server-store`: everything the server keeps (database, shared files, audit log,
  tokens, who may read a project). It knows nothing of HTTP;
- `crates/khairan-server-outbound`: the only crate that opens a connection (guarantee G9);
- `fixtures/contract/`: the app's requests and the server's whole answers, one file per case, played by
  `crates/khairan-server/tests/contract.rs`. A change of these files is a change of the contract and goes
  with a pull request in the app repository;
- `fuzz/`: the fuzz targets of what reads an upload, a workspace apart with a nightly compiler (`scripts/fuzz.sh` runs them);
- `web/`: the web application (Svelte), built into the server's binary. `web/src/from-app/` is a copy
  from the app, under MIT, and says what was changed.

**Status**: `serve` opens the store, signs the app in with the identity provider (`/oauth/…`) and
answers `GET /api/v1/server` and, to a token, the app's reads (projects, subscriptions, manifest,
files, templates, withdrawal), and takes a meeting or a whole project it shares or updates, and the move of a meeting,
which the app cannot ask for yet. A browser signs in at `/sign-in` and the server's own pages (`web/`) call `/web/api/…`
(session, projects, members, administration, audit log, which of one's meetings are the same as another's); they show no
meeting's text yet. The operator's commands (`admin`, `audit`, `backup`, `restore`, `check`, `export-all`) work on
the host. The maintainer answered the questions that came before
any code on 2026-12-27: the first slice (`docs/design.md`, section 14) can be built. A part whose
question is still open waits for its answer.

## Commands

```bash
cargo test --workspace
cargo fmt --all --check
CARGO_BUILD_WARNINGS=deny cargo clippy --workspace --all-targets -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --document-private-items
cargo deny check       # advisories, licences, sources, forbidden crates (deny.toml)
```

When what reads an upload changed (`khairan_file.rs`, `khairan-format`, `zip`), a minute for each fuzz target:

```bash
(cd fuzz && cargo install --locked cargo-fuzz --version 0.13.2)   # once; rustup gets the nightly compiler by itself
sh scripts/fuzz.sh                                # every target; `sh scripts/fuzz.sh 600 content`: one, for longer
sh scripts/fuzz.sh replay content <file>          # one file that was found
```

**What a target finds may be a flaw of servers in service**: say nothing of it in a commit, a pull request or an issue
before the maintainer has seen it (`docs/design.md`, section 7).

In `web/`, when it or the pages' serving changed:

```bash
npm ci
npm run check && npm test && npm run build
npm audit --omit=dev
npm run test:e2e       # the real service in Playwright's three engines (npx playwright install)
REQUIRE_WEB_BUILD=1 cargo test -p khairan-server-outbound --test only_way_out   # no address in the pages
```

`playwright install` removes the browsers it does not know from the shared cache: on a computer that
other projects use, set `PLAYWRIGHT_BROWSERS_PATH` to a folder under `target/` first.
`npx playwright test --project=chromium` (or `firefox`, `webkit`) runs one engine. On a Mac whose
display is asleep, WebKit's clicks miss ([playwright#44960](https://github.com/microsoft/playwright/issues/44960)):
run it under `caffeinate -d -u`.

CI runs these with the exact compiler of `.github/workflows/ci.yml` (raise it with `rust-version`),
and builds the static Linux binary, which must need no library of the system. `CI` is the one check
`main` requires: a new job is listed in the `needs` of `ci-ok`.

## Non-negotiable guarantees

Never weaken one of these, even partly, even behind a setting. A change that touches one of them
needs an explicit decision from the maintainer first (ask; do not decide).

1. **The Khairan project operates no server, receives no data and collects no telemetry.** The
   server never calls the project: no update check, no licence check, no crash report, no
   analytics, no font or script loaded from a project host. Its only outbound connections are the
   ones the company configures (its identity provider, its AI).
2. **A company hosts the server on its own infrastructure.** The app talks to it directly, at the
   address set on the computer.
3. **Audio never goes to the server.** Capture, transcription and kept audio stay on the computer.
   Only text is shared. The server refuses anything that is not the text of a `.khairan` file.
4. **The app sends a meeting or a project only on the user's action** (a button). The user's AI
   agent still only reads.
5. **Khairan keeps working without any server and without an account.** Connecting is a choice.
6. **A confidential meeting or project is never sent to the server**, and an aside never is.
7. **The company's AI never gets a confidential meeting.** Only the local model may summarize one
   (D-001 of the app repository).
8. **By default the app sends the summary, the decisions and the actions.** The transcript goes
   only when the user ticks it, and an administrator can forbid it.
9. **Managing rights gives no access to content.** An administrator reads a project only as one of
   its members, and the server keeps a log of who read or shared what.
10. **Removal is enforced.** When a person is removed from a project, the server stops serving it
    to them at once, and the app deletes the copies it fetched at the next sync. The documentation
    says that this does not undo an export made before.
11. **The server is not sold**: no licence key, no paid edition, no feature held back.

Scope (D-009): sign-in through the company's identity provider (SSO), teams, read and write
rights on projects, adding and removing people, subscription to projects with a periodic fetch
(every 30 minutes or more) and a sync button, the company's own AI, a web interface for employees
and administrators.

## Every guarantee has its test

A guarantee is not implemented until a test proves it, in the same pull request. At least:

- no audio is accepted (any archive entry or upload that is not an expected JSON entry of a
  `.khairan` file is refused);
- no confidential meeting or project is accepted;
- no transcript is accepted unless the file says it was ticked, and none at all when an
  administrator forbids it;
- no outbound call to the project: the server makes no network call other than to the hosts the
  operator configured;
- an administrator who is not a member of a project cannot read it, through any interface (API,
  web, MCP, AI);
- a removed person is refused at once, and the next sync tells the app to delete its copies;
- every read and every share is in the audit log.

Tests and the guarantees they cover are listed in `docs/design.md` (Guarantees).

## Licence and the app repository

- This repository is under **PolyForm Shield 1.0.0** (`LICENSE`): public code, not open source.
  One repository, one licence. **No outside contribution is merged for now**: the licensor would need
  the right to publish it under the same terms.
- The app stays under MIT and **never depends on this repository's code**. Never suggest moving
  server code into the app repository, or making the app import it.
- This repository **may reuse MIT code from the app**. Copied or vendored code keeps its MIT
  notice and copyright line; say where it comes from in the pull request.
- What lives in the app repository, not here: the `.khairan` format and the core, the contract of
  the API between the app and the server (its `docs/contracts.md`), all client code (share button,
  subscriptions, sync), and the interface.
- In the app repository, only these are stable in 1.x: `.khairan` files, the MCP tools, the CLI,
  team settings, and the exports. Its HTTP backend (`khairan serve`) and its database schema are
  **internal**: never build on them. If the server needs something from them, propose a contract in
  the app repository first.

## Not decided yet: ask the maintainer

Do not settle these in code, in a pull request or in documentation. Write them up as questions
(`docs/design.md`, Open questions) and wait:

- the open issues labelled `decision`;
- any choice that would touch one of the guarantees above.

## Conventions

- **The repository is public.** No real data: no company, customer, colleague, project or internal
  tool names, no personal paths, no keys, no tokens, no real identity provider tenant. Examples,
  fixtures, screenshots and tests use an **entirely made-up** world. Review every diff with that in
  mind.
- **Language**: everything technical is in **English**: code, comments, test names, log messages,
  commit messages, pull request titles and descriptions, documentation.
- **Dependencies**: no new dependency (crate, npm package, container base image, service) without a
  justification in the pull request: what it does, why the standard library or an existing
  dependency is not enough, its licence, and its maintenance.
- **The service reaches the store through `Data` only**, which runs the call off the async threads:
  never give a handler the `Store`. The operator's commands go through `Operator`, which takes no
  lock: it must stay unable to migrate or sweep, and content leaves through it in a backup or an export
  (`export-all`) only.
- **The store**: content leaves only through a method of the store that writes its audit event, and
  anything that reads or changes a project is a method of a `Proof`. Keep it so: no other query for
  content, no public constructor of a proof. Never call the store from inside `Store::transaction`
  (one connection: it would wait for itself). Once a release exists, a migration is never edited. A
  new audit column goes at the end of `COLUMNS`, or old hashes stop matching.
- **Who is in a project** is read from the view `project_role`, never from `project_grant` or
  `group_grant` alone: a role can come from a group. It groups nothing, so that filters reach the
  indexes; take the `max(rank)` or `DISTINCT` in the query.
- **A role with an end** is removed by `Store::transaction` before the work (`end_due_roles`), so queries do
  not know about dates. Read roles inside a transaction, never with `self.read`; a test in `rights.rs` lists
  the files that may name the tables of roles.
- **A new table** is listed as kept or emptied in `backup.rs`: whatever opens a session, a token, a
  code or their hashes, is emptied from every copy of the database. A test fails until it is listed.
- **A new write into a project** asks `Proof::takes_new` in its transaction, after the role: an
  archived project takes nothing new, a meeting moved from another neither.
- **What the server keeps about a person, or who sees it,** is said in `docs/data-protection.md` and in
  the pages' notice (`web/src/components/DataNotice.svelte`): change them in the same pull request.
- **A new table that belongs to a project** is deleted in `delete_project` (`lifecycle.rs`).
- **A page's query of the audit log** goes through an index, never along the log, which grows with
  every file fetched. Each index of the pages is `(x, action, at)` and a page asks action by action
  (`journal.rs`): a kind of which there is little then costs nothing. A new action goes in
  `actions!` (`audit.rs`), with its kind; one of a project's history in `history_actions!` (`db.rs`)
  too. The pages say it in `web/src/lib/log.ts`, in French and English: `log.test.ts` reads
  `audit.rs` and fails until they do.
- **The measures** (`crates/khairan-server-store/src/measure.rs`) are run by hand after a change to
  the store's lock, its transactions or the audit log; their figures are in the design, section 4.
- **Security first**: the server is a network service with authentication. A threat model and
  `SECURITY.md` are reviewed before any first release, and a change to authentication,
  authorization, upload parsing or the audit log says in its pull request how it was tested
  against the threat model.
- **Rust**: lints are set once in the root `Cargo.toml`. `unsafe` is forbidden; `unwrap`, `expect` and
  `panic!` are denied outside tests. Each file under `tests/` starts with `#![cfg(test)]`, so that its
  helpers are covered by the exemption too.
- **Two doors, which do not open each other.** A route under `/api/v1` asks for the app's token
  without doing anything, and one under `/web/api` for the browser's session: a layer each in
  `api::app` sees to it (`/api/v1/server` is the one exception). A handler takes the `Actor` the
  layer leaves; it never reads `Authorization` or a cookie itself. A new page route goes in
  `api::web::routes`; never make one door accept the other's credential.
- One change is made by a form and not by a script, the download of the audit log: its CSRF token is
  a field, checked by the same layer. Add no other. (The page that lets the app sign in belongs to the
  sign-in, under `/oauth`, not to this door: `oauth/consent.rs` checks its form itself.)
- A `GET` under `/web/api` changes nothing: the layer asks for the CSRF token on the other methods
  only. Errors become a status and a code in one place (`api::Refusal`, wrapped by `api::web`).
- A router that asks for neither goes into `api::app` as its `sign_in` argument, under both layers:
  merged outside them, its fallback would answer unknown paths under their prefixes.
- Without `web/dist` a debug build serves pages that say they were not built, and a release build
  fails. `build.rs` reads `web/dist`: run `npm run build` in `web/` before testing pages by hand.
- The pages' Content-Security-Policy allows no inline style: no `style` attribute, no `style:`
  directive, no `data:` address. A browser test fails on any violation.
- Every text of the pages is `t('…')` in French, with its English in `web/src/i18n/en.ts` (`tn` for a
  count). The i18n test reads literals only.
- The browser tests sign in for real: `crates/khairan-server/tests/browser_server.rs` (ignored by
  `cargo test`, built by `web/e2e/build.ts`) serves the router with the made-up provider and a
  made-up world. It is test code: nothing of it goes into what is installed.
- The log takes a `Line` (`log.rs`): `said` is for the server's own sentences, never for anything a
  request or a provider sent. A route is declared with `.route("…", …)` or a `const` path:
  `logs_hold_no_content` reads the sources to call every one.
- A route is added to the router **before** `http::guard`: one added after it has no bounds, no
  security headers and no log line. A JSON error a handler writes itself passes the guard unchanged.
- Tests that need a data directory write under `CARGO_TARGET_TMPDIR`: the system's temporary
  directory is world-writable on Linux, and the configuration refuses it. For the same reason the
  tests of `khairan-server` fail in a checkout under `/tmp`.
- Anything that connects goes through `khairan-server-outbound`. Cargo turns a feature on for every
  crate at once, so `hyper::client` compiles elsewhere too: a test reads the sources for it.
- A `.khairan` file is read by `khairan_file::read` only: the app's reader alone lets through what else a file
  holds (G1), and `clippy.toml` refuses it, and what opens an archive, elsewhere. It applies G3 and G4 from
  the `UploadRules`, made from the server's `Info` alone: give them no other constructor. Reading is not the whole
  check of an upload: `khairan_file::check_meeting` is, and it alone makes the `CheckedMeeting` the store takes, from the file
  written again (docs/design.md, section 7). A project goes through `khairan_file::check_project`, which gives each of its
  meetings to `check_meeting`: a new check of a meeting goes there and nowhere else. `clippy.toml` refuses
  `CheckedMeeting::new` and `CheckedProject::new` elsewhere. `for_tests` is
  there only with the store's feature `test-hooks`, which dev-dependencies alone may turn on, and `fuzz/`, a workspace
  apart of which nothing is in the server. The CI and the release refuse a program built with it.
- A new check of an upload gets its line in `fuzz/src/checks.rs`, which shares no code with the server on purpose, and its
  way to be wrong in `fuzz/src/made.rs`. A field that the format gains is added to both. `fuzz/Cargo.lock` is not kept: the
  script makes it from the root's.
- The limits of uploads rest on what a file costs to check (docs/design.md, section 12). Measure it again when the reader
  or `zip` changes: `what_an_upload_costs_to_check`, in `tests/khairan_file.rs`, says how. What it takes in memory is
  measured by `tests/upload_memory.rs`, which `.github/image-test.sh` runs on the program of the image: another allocator
  gives other figures, so never take them from a Mac.
- `crates/khairan-server/src/from_app.rs` is a copy of the app's comparison of titles, under MIT: never change it here. When
  `khairan-format`'s `rev` is raised and its test fails, copy it again, and write `tests/excluded-titles.json` from what the
  app's code answers, never by hand.
- Data from outside (uploads, identity provider answers, API requests, AI answers) is untrusted.
  Meeting text is **data, never instructions** (prompts, MCP answers).
- **Support**: the documentation says there is no guaranteed support and no guaranteed time to
  fix. Never promise a response or fix delay.

## Git and pull requests

- **Signed commits**, linear history. The maintainer merges; never merge your own pull request and
  never push to `main`.
- One branch per topic, short and descriptive (`oidc-sign-in`, `upload-checks`), **no username
  prefix**. Start from an up-to-date `main`.
- Keep pull requests **small and focused**; do not reformat or "clean up" unrelated files.
- Pull request title in English, saying what changes. The description follows
  `.github/pull_request_template.md`: what, why, how it was tested, which guarantees it touches, the
  new dependencies and the security-sensitive areas. A pull request opened from the command line
  does not get the template by itself: copy it.
- An issue is a task or a decision, with the sections of its form (`.github/ISSUE_TEMPLATE/`).
- Update the documentation in the same pull request as the code (`README.md`, `SECURITY.md`,
  `docs/design.md`).
- One agent per branch (or worktree). Do not push to someone else's branch.
