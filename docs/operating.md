# Running khairan-server

For whoever installs and looks after the server of a company. Orbis and `orbis.example` are made up:
put your own.

> **There is no release, and the app cannot share anything yet.** The server takes a meeting or a whole project through
> its API, people can sign in from the app, and the server can be backed up and restored. There is no guaranteed support and no guaranteed time to fix.

**What you answer for**: the host, its disk encryption, the backups, TLS, the registration at the
identity provider, who can write the configuration, and applying updates. **Anybody with root on the
host, or with a backup, can read every shared meeting.** The server never calls the Khairan project,
so it cannot say that it is out of date: watch the releases and security advisories of this
repository ([`SECURITY.md`](../SECURITY.md)).

## What to plan

Measured on the server itself, with made-up companies of 50, 500 and 5,000 people holding **a year of
use**: teams of 10, a project each, 200 meetings shared by each person, each meeting received by the 10
of its team. The machine was a 14-core Apple laptop with an SSD, running macOS and doing other work:
**none of this was measured on a Linux server**. Run it on yours:
[`sizing.rs`](../crates/khairan-server/tests/sizing.rs) says how.

### Disk

| People | Database after a year | Files, at 20 kB a meeting | Files, at 100 kB a meeting |
|---|---|---|---|
| 50 | 60 MB (measured) | 200 MB | 1 GB |
| 500 | 580 MB (measured) | 2 GB | 10 GB |
| 5,000 | 5.8 GB (measured) | 20 GB | 100 GB |

- The **database** is mostly the audit log, about 500 bytes an event, one for every meeting a computer
  receives. It stops growing once the log is as old as `audit_log.retention_days`.
- The **files** never go by themselves. Their size is not measured: 20 kB stands for a summary with its
  decisions and actions, 100 kB for one with its transcript. Count yours: meetings shared a year times
  what a `.khairan` file of yours weighs.
- Add, for each backup you keep on the host, as much again; for an update, the database once more for
  30 days (section 6); and 1 GiB the server keeps free, under which it takes no new meeting.

#### Storage limits

The server can also stop before the disk is short: how much **a project**, **a person** and **the whole
server** hold, in megabytes (1,048,576 bytes), under `[policy]`. None is set by default.

```toml
[policy]
max_project_mb = 2048
max_person_mb = 1024
max_server_mb = 20480
```

Where to start, for files of 100 kB a meeting and about a year ahead. Each is several times what the table
above expects, so that nobody meets it in ordinary use and a script does:

| People | `max_project_mb` | `max_person_mb` | `max_server_mb` |
|---|---|---|---|
| 50 | 512 | 256 | 5120 |
| 500 | 1024 | 512 | 40960 |
| 5,000 | 2048 | 1024 | 409600 |

- Give `max_server_mb` less than the disk: the database, the backups kept on the host and the reserve of
  1 GiB need their room too.
- A limit counts the shared files, not the database. Two meetings of the same bytes count twice.
- A project's template, which holds its context, counts in no limit: one for a project, under 250 kB.
- A limit that could not take one file of the largest size (`max_file_bytes`) is refused at the start.
- **What a person meets**: a share or an update that would pass a limit is refused, nothing is stored, and the
  app is told which limit (`storage_full`, with `project`, `person` or `server`). Reading, syncing,
  withdrawing and the log go on. They make room by withdrawing a meeting; an owner of a full project can
  remove meetings there; a full server is yours to raise, or to empty of old projects.
- Lowering a limit deletes nothing: it only stops what is new. An update no larger than what it replaces is
  always taken.
- Each person sees what they hold on « Mon compte », who may share in a project what it holds, and the
  administrators what each project holds. Nobody sees what another person holds.

### Memory and processor

| People | Memory at rest | Memory, 16 requests at once | What there is, asked by every computer at once | Meetings received a second |
|---|---|---|---|---|
| 50 | 22 MB | 46 MB | 50 answers in 0.2 s | 166 |
| 500 | 34 MB | 58 MB | 500 answers in 1.3 s | 178 |
| 5,000 | 136 MB | 165 MB | 5,000 answers in 19 s | 167 |

**2 processor cores and 1 GB of memory**: the table is far under it, and the rest is for the files that people share.
An ordinary one is checked in a few milliseconds. One made to be heavy, which only somebody of the company who may share
can send, takes some 454 MB for a few seconds, so the server checks one file at a time. With the files that wait
(128 MB at most) and the service itself, that is 747 MB. The 454 MB were measured on Linux, on the program of the image
([`design.md`](design.md), section 12), and hold for it alone: built from its sources on a Mac, it went up to 3.7 GB.

An answer to « what is there »
for a project of 2,000 meetings takes about 10 ms of processor, a meeting received about 2 ms. With
5,000 people, the server took 10 s to start and `audit verify` 33 s. 5,000
people syncing every 30 minutes ask 3 times a second. The requests that wait on the disk, each meeting
received, go one at a time: that is what a slow disk slows.

A whole project shared at once, up to 2,000 meetings, waits for the disk once for each: 8 to 20 s on this laptop, where
the disk takes 9 ms each time. The others are held for less than half a second of it. The app gets its answer at the
end, so a proxy must wait for it at least 60 s, which is what most do.

Your identity provider gets a request from the server every 15 minutes for each person signed in:
6 a second for 5,000 people.

### Backups

A backup flushes each file to the disk before it goes on: about **6 ms a file** on this laptop, so one
minute for 10,000 meetings and 11 minutes for 100,000. A million would take close to two hours (not
measured). The server serves meanwhile. A snapshot of the volume, taken with the server stopped, is
the other way for a large company.

### Limits, and what this does not cover

- A project holds **2,000 meetings**: a team of 10 sharing 200 each fills one in a year. Ask your
  teams to start a new project.
- One computer gets at most 500 projects and 50,000 meetings, one manifest a minute and 5,000 files in
  10 minutes; a person stays signed in on 20 computers and 20 browsers.
- One person sends at most 2 files at once, 30 a minute and 2,000 a day, most refused ones included: 300
  meetings sent one by one take 10 minutes, and a whole project is one file. Their files take at most 30 s to
  check in 10 minutes, which only files made to be slow reach. A file has two minutes to arrive, which takes
  2.3 Mbit/s for one of 32 MB. `max_file_bytes` lowers that size. A proxy in front of the server must let a body of
  that size through.
- Not measured: a Linux server and its disks; TLS; many people sharing at once; the pages;
  many people signing in at once; more than one year of meetings; files near the largest size.

### Browsers

The pages are tried with Playwright's builds of **Chromium, Firefox and WebKit**: its tests run in
the three at every change. Safari itself, Edge, the Firefox a company installs and browsers on phones
have not been tried: Playwright's WebKit is not Safari, and a narrow window is not a phone.

## 1. Register the server at your identity provider

Any OpenID Connect provider. Create a **confidential client** (authorization code flow, with PKCE):

| What | Value |
|---|---|
| Redirect address | `https://meetings.orbis.example/oauth/callback` |
| Scopes | `openid profile email`, and `groups` and `offline_access` if the provider lists them |
| Client authentication | the secret, as HTTP Basic or in the form |
| Groups | a claim of the ID token that lists a person's groups (`groups` by default) |

Keep the client id and the secret. To manage the server by group, create one, here
`meetings-admins`, and send it in the claim. Some providers send no group: see section 4.

### Let the server ask again

Every 15 minutes of use the server asks the provider whether a person may still come in, and which
groups they are in. That takes a **refresh token**. Without one it works, and everybody signs in again
once a day. What follows comes from each provider's documentation and was **not tried** against any of
them.

| Provider | To allow it |
|---|---|
| Keycloak | Keep `offline_access` among the client's optional scopes, and give people the realm role `offline_access` (both are the default). « Offline Session Idle » (30 days by default) must be at least a few days. Signing a person's sessions out does not end offline tokens: disable the account, or revoke its offline sessions |
| Microsoft Entra ID | Add the delegated permission `offline_access` to the application registration, with the administrator's consent so that nobody is asked |
| Okta | In the application's general settings, allow the grant type « Refresh Token ». With a custom authorization server, its access policy must allow `offline_access`. Rotating the token after every use works |
| Google | Not supported: Google gives a refresh token for a parameter of its own (`access_type=offline`), which the server does not send. People sign in once a day |

A provider that lists `offline_access` and does not let this client ask for it refuses the sign-in
itself: the log says `sign_in_not_completed`. The identity token given at a refresh must carry the
groups as the one of a sign-in does: a provider that leaves them out then takes the person's groups away
at the first question. An identity token that does not pass renews nothing and the log says why
(`directory_not_asked`): after a day of it, sign-ins end.

**What a person sees when they sign in from the app**: after the provider, a page of this server asks
them to let Khairan on their computer sign in as them, with their name as the provider gives it
(`name`). Nothing is given until they press « Autoriser ». A proxy in front of the server must let
`GET` and `POST /oauth/consent` through, with their cookies and the `Origin` and `Sec-Fetch-Site`
headers as the browser sent them.

## Check what you download

From the first release on, each one holds an archive per architecture, `SHA256SUMS` and its
signature `SHA256SUMS.sig`. Check them **before** installing anything, with the public key of
[`release-signers`](../release-signers), taken from the `main` branch of this repository and not
from the release. It is the release key of the Khairan application: its fingerprint is
`SHA256:cVy45Aj++geRYY+SECDc0QWkd3WQQ6H+nBMPjKV9+PY`, which
[the application's repository](https://github.com/khairan-app/khairan/blob/main/crates/khairan-core/release-signers)
shows too.

In the folder that holds the downloaded files:

```sh
ssh-keygen -Y verify -f release-signers -I contact@getsteno.app -n khairan-server-release \
  -s SHA256SUMS.sig < SHA256SUMS
sha256sum -c --ignore-missing SHA256SUMS
```

The first line must say `Good "khairan-server-release" signature`, the second `OK` for each file you
downloaded. Stop otherwise.

**The image** is checked by its digest, which the same signed file gives on its last line:

```sh
grep ' ghcr.io/khairan-app/khairan-server:' SHA256SUMS
```

Write it, and not a tag, wherever you name the image: a tag can be moved, a digest names one image
and Docker refuses any other. In `compose.yaml`:

```yaml
    image: ghcr.io/khairan-app/khairan-server@sha256:<the 64 characters of that line>
```

Each file, and the image, also has a GitHub attestation saying which workflow run built it from
which tag. With the GitHub CLI:

```sh
gh attestation verify khairan-server-<version>-linux-amd64.tar.gz --repo khairan-app/khairan-server \
  --signer-workflow khairan-app/khairan-server/.github/workflows/release.yml
```

The build is reproducible: `scripts/release/build.sh` on the tag, with the compiler and the Node.js
of the workflow, gives the binary of the archive.

## 2. Install

One server per data directory, on a local disk. The server leaves 1 GiB of it free. Build from the
source, on Linux, with the compiler of `rust-version` in `Cargo.toml` and `musl-tools`
(`aarch64-unknown-linux-musl` and `arm64` on an ARM host). Cargo fetches the crates from crates.io
and, for the reader of `.khairan` files, the app's public repository on GitHub (MIT):

The web pages go into the binary, so they are built first, with Node.js 22.12 or later (nothing of
Node.js is needed to run the server):

```sh
(cd web && npm ci && npm run build)
rustup target add x86_64-unknown-linux-musl
cargo build --locked --release --target x86_64-unknown-linux-musl
```

### In a container

```sh
install -D target/x86_64-unknown-linux-musl/release/khairan-server target/image/amd64/khairan-server
docker build -t khairan-server .
```

No image is published yet. Docker 25 or later, with Compose. Copy `deploy/` to the host, for
instance to `/srv/khairan`, and there:

```sh
# Yours: the address, the provider, the client id, the group.
$EDITOR config.toml Caddyfile
chmod 644 config.toml
# The secret, readable by the image's user (65532) and nobody else.
(umask 077 && cat > client-secret)    # paste it, Enter, Ctrl-D
sudo chown 65532:65532 client-secret
sudo chmod 400 client-secret
# Where backups are written.
sudo install -d -o 65532 -g 65532 -m 700 backup
# The certificate of meetings.orbis.example and its key, for the proxy.
mkdir tls    # then put certificate.pem and key.pem in it
docker compose run --rm server check-config --config /etc/khairan-server/config.toml
docker compose up -d
docker compose ps    # the server says "healthy"
```

The server runs as a user that is not root, with no capability, on a read-only file system, and needs
no `/tmp`. Its data is in the volume `khairan_data`. The image has no shell: every command is the
binary itself.

### The binary alone

From the first release on, the archive of your architecture holds the binary,
`config.example.toml`, the systemd unit `khairan-server.service`, the licence and the notices: unpack
it, and take those files in the commands below. The unit goes to `/etc/systemd/system/`, then
`sudo systemctl enable --now khairan-server` replaces the last command.

The host needs its certificate authorities (the `ca-certificates` package of most systems): without
them, and without `identity_provider.ca_file`, the server does not start.

```sh
sudo install -m 755 target/x86_64-unknown-linux-musl/release/khairan-server /usr/local/bin/
sudo useradd --system --user-group --no-create-home khairan
sudo install -d -o khairan -g khairan -m 700 /var/lib/khairan-server /var/backups/khairan-server
sudo install -d -m 755 /etc/khairan-server
sudo install -m 644 docs/khairan-server.example.toml /etc/khairan-server/config.toml
sudo install -o khairan -g khairan -m 400 /dev/null /etc/khairan-server/client-secret
sudoedit /etc/khairan-server/config.toml
sudo tee /etc/khairan-server/client-secret >/dev/null    # paste it, Enter, Ctrl-D
sudo -u khairan khairan-server check-config --config /etc/khairan-server/config.toml
sudo -u khairan khairan-server serve --config /etc/khairan-server/config.toml
```

Run the last line under your service manager, as that user. It logs to standard error and stops
cleanly on `SIGTERM`: see [Stop it](#stop-it) for how long that may take.

### Stop it

On `SIGTERM` the server takes no new connection, gives the requests in progress 10 s, and then **waits for what it is
writing**. A project of 2,000 meetings takes up to 20 s to write on the laptop of [What to plan](#what-to-plan), so a
stop may take 30 s there, and more on a slower disk. Give it **60 s** before it is killed.

- `deploy/compose.yaml` says so (`stop_grace_period`). Docker alone gives 10 s: `docker stop -t 60 <container>`.
- systemd gives 90 s unless told otherwise, and `khairan-server.service` leaves it so.

Killed in the middle, it loses nothing that it had answered for, and keeps nothing of the project it was writing: the
next start removes the files left. Who was sharing it sends it again.

## 3. Configure, and TLS

The administrators read the rules the server runs with on the « Règles » page of the administration,
each with its key; they are changed here only. Every key is in [`khairan-server.example.toml`](khairan-server.example.toml). The server does not
start on an unknown key or an unsafe setting, and says all that is wrong at once. A change takes a
restart (`docker compose restart server`).

### Who can write the configuration

The server does not start, and says what to type, when:

- the client secret can be reached by others than its owner (`chmod 600`);
- a group or others can write to the configuration file or to `identity_provider.ca_file` (`chmod go-w`);
- others can write to a folder above any of these three files (`chmod o-w`, or for a shared folder such
  as `/tmp`, move the file).

A group that can write to such a folder is accepted, and its members can replace the file: check that you
trust them. **In a container the server sees only its mounts**: a read-only mount passes whatever the
folder's mode, and who may write to it on the host is for you to check, there:

```sh
namei -l /srv/khairan/config.toml    # the owner and mode of every folder above, and of the file
```

No `w` should show for others, nor for a group you do not trust.

**Kubernetes**: a `ConfigMap` or `Secret` mounted read-only, the default, is accepted. A `Secret` with
`fsGroup` is readable by the group, which the rule of the client secret refuses: give the secret in
`KHAIRAN_OIDC_CLIENT_SECRET` instead. **systemd's `LoadCredential` was not tried.**

**TLS** ends in one of two places:

- **at a reverse proxy**, as in the Compose example: `[reverse_proxy].addresses` lists where the proxy
  connects from, so that the server knows who calls, **and serves nobody else**. If your network already
  uses `172.30.57.0/24`, change the subnet in `compose.yaml` and that address together;
- **at the server**, with `[tls]` and no `[reverse_proxy]`.

Certificates are read at start: restart after renewing them.

**With addresses in `[reverse_proxy]`**, list every address the proxy connects from, IPv4 and IPv6, each
on its own (no range). A connection from another address is closed without an answer, the proxy shows
`502`, and the log says `connection_refused`. In a container network, give the proxy a fixed address, as
`compose.yaml` does: a proxy whose address changes is refused until the new one is listed. From the
computer itself (`127.0.0.1`, `::1`), an address that is not listed gets `/healthz` and `/readyz` only, so
a proxy on the same computer is listed too. A check made from elsewhere (a load balancer, a probe of an
orchestrator) goes through the proxy, comes from a listed address, or runs `khairan-server health` inside.
The metrics port is not concerned. Without `addresses` the server serves whoever reaches it.

**Certificate authorities**, to trust the identity provider's certificate. The image has none. The
Compose example mounts the host's bundle, `/etc/ssl/certs/ca-certificates.crt` (on Red Hat and its
family, mount `/etc/pki/tls/certs/ca-bundle.crt` there instead). So the host's package updates keep
it current, and **the server reads it at start: restart it after an update of the bundle**. An
authority of your company goes in the host's bundle, or in `identity_provider.ca_file` (mount the
file too).

**Nothing deletes a shared meeting by itself**: it stays until the person who shared it, or an owner of
the project, removes it. The retention set in the app covers the computers only. The audit log has its
own, one year unless you change it. Count the disk with that in mind.

### Team settings

The server can hand one [team settings](https://github.com/khairan-app/khairan/blob/main/docs/team-settings.example.toml)
file to everybody who signs in. Make it with the app, which writes a valid one: « Réglages → Exporter », or
`khairan settings export team-settings.toml`. **An export holds every setting of yours that is not personal**:
keep only the lines that you mean everybody to have. Then name the file in the configuration, and restart:

```toml
[policy]
team_settings_file = "/etc/khairan-server/team-settings.toml"
```

In a container, mount the file as the configuration is mounted, and give its path inside the container.

**Every connected app takes it at its next sync**, and applies it to the work space as a settings import. It
can, for instance, add words to the vocabulary and to the excluded titles, set the team's name, the interface's
language and the consent message, lower the budgets of the AI agent, and turn on the writing of summaries after
each meeting. It can never turn on automatic correlation, API keys or automatic updates, make the app capture more
(a call app it adds comes disabled), change how long anything is kept, touch the personal space, or change which
AI a person uses. An import undoes nothing: removing a line, or the whole key, leaves on each computer what was
already applied.

- The server refuses to start on a file it cannot read, that anybody can write to, that is over 1 MB, that is not TOML, whose `steno_format`
  is not 1, that holds `[company_ai]`, which is kept for later, or whose `privacy.excluded_titles` is not a list of texts.
  `check-config` says the same without starting.
- It does not check each other setting. A file that the app refuses changes nothing on anybody's computer.
- A word of `privacy.excluded_titles` is looked for anywhere in a title, without case or accents: a short one is found
  inside longer words too. The app makes a meeting whose title holds one confidential. The server refuses it if it
  is sent all the same. A word with no letter and no digit (`***`, an emoji) excludes
  nothing, in the app and here.
- **Check how many of these words are in effect.** A key written wrong (`excluded_title`, `[Privacy]`, or outside
  `[privacy]`) is ignored by the app and by the server, and nothing is then excluded. The server says the number at each
  start (`team_settings_loaded`, section 8), zero included, and so does `check-config`. It never says the words. Those
  that exclude nothing are not counted.
- It hands the file out written again, **without its comments**, and without
  `privacy.transcript_retention_days` and `privacy.audio_retention_days`, which it says at start.
- Whoever can write the file chooses these settings: keep it as you keep the configuration. It is not part of a
  backup.

## 4. Name the first administrator

With `access.admin_group`, its members administer once the provider has said so: at their next sign-in,
or within 15 minutes for who is signed in.
Without a group, the person signs in from the app once, and you name them:

```sh
docker compose exec server /khairan-server admin list --config /etc/khairan-server/config.toml
docker compose exec server /khairan-server admin bootstrap <person id> --config /etc/khairan-server/config.toml
```

It works only while nobody administers. An administrator reads no content by that role.

### Groups that open projects

An administrator chooses which groups of the directory the server knows, by the **value** the provider
puts in the groups claim and a name people will read. Owners can then give a group a role in their
project. The value is compared exactly: many providers send a name, Microsoft Entra ID sends the group's
identifier unless configured otherwise. Who is in a chosen group is learnt at their next sign-in, or
within 15 minutes for who is signed in with a refresh token. This is the « Groupes » page of the
administration.

**Who administers such a group matters as much as who is in it**: they can open every project the group
has a role in, to themselves or anyone. The project's owners see that someone joined; nobody is asked.

With the binary alone, write each command of this page as
`sudo -u khairan khairan-server <command> --config /etc/khairan-server/config.toml`.

## 5. Back up

While the server runs, into a folder that does not exist yet:

```sh
day=$(date +%F)
docker compose exec server /khairan-server backup /backup/$day --config /etc/khairan-server/config.toml
docker compose exec server /khairan-server check /backup/$day --config /etc/khairan-server/config.toml
```

With the binary alone, the folder is, for instance, `/var/backups/khairan-server/<date>`.

The audit log says `backup_made` as soon as a backup starts, whether it then ends or not: without
that event there is no backup. One an hour adds about 1.3 MB a year to the database.

Copy it off the host, and treat it as the data itself: **it holds every shared meeting**. It signs
nobody in. The client secret and the configuration are not in it: keep them too.

A backup cut by a crash or a kill leaves a folder without the file `complete`. It is refused by
`restore`, but **it still holds shared meetings: delete it** (`sudo rm -rf backup/<date>`). Delete old
backups too: a meeting withdrawn since is still in them.

`check` without a folder looks for damage in the live data. Beside a running server, it waits up to 30 s before it says
that a file written in the last hour is nobody's: a share may be about to end. `audit verify` checks the audit log's
chain, and `audit export` prints it as JSON lines, for your own log system.

An administrator also reads, verifies and downloads the log in the pages. A downloaded file is whole
when its last line holds `"action":"audit_exported"`; otherwise it was cut, and must be downloaded
again.

### Export everything

To leave the server, or to hand over what it holds, into a folder that does not exist yet:

```sh
docker compose exec server /khairan-server export-all /backup/export-$(date +%F) --config /etc/khairan-server/config.toml
```

It writes every shared meeting as the `.khairan` file the server keeps, one folder per project, with the project's
template (`project.khairan`) when it has one, and `export.json` (projects, members and roles, who shared what, which meetings are the same one; [`design.md`](design.md), section 4). The
[README](../README.md#leaving) says how the app opens them. It takes the room of the shared files
again, and of a copy of the database while it runs. A meeting moved while it runs is in the project it was in at the start,
even if that project was deleted since.

**It is not a backup**: `restore` does not take it, and it holds no role, account or log that a server
could be filled from. **Protect it as a backup**, for it holds everything that was shared, with names
and addresses, readable by whoever has the files. It is written for its owner alone.

A command that fails removes its folder. A folder without `export.json`, left by a crash or a kill,
is not whole, and **may hold a copy of the database**: delete it. The audit log says
`everything_exported` as soon as an export starts, whether it then ends or not.

## 6. Update

Back up first.

**With a released image**, check the new release as in [Check what you download](#check-what-you-download),
note the digest your `compose.yaml` names today, write the new one in its place, then:

```sh
docker compose pull server
docker compose up -d
docker compose logs --tail 5 server
```

To undo it, write the previous digest back **and restore the backup made before the update**.

**With the released binary**, check the new archive the same way, stop the server, install the new
binary and the unit, start it.

**Built from the source**:

```sh
docker tag khairan-server khairan-server:previous
# Build the binary and the image as in section 2.
docker compose up -d
docker compose logs --tail 5 server
```

With the binary alone: stop it, install the new binary, start it.

A new version may bring the database to a newer schema. It then keeps the database as it was for 30
days, as `server.db.before-update` in the data directory, and needs that much free room to start.

**To undo an update**, put the previous version back **and restore the backup made before the
update**: an older server refuses a newer database, and leaves it as it is.

```sh
docker tag khairan-server:previous khairan-server
# Then section 7.
```

### Knowing that there is one

The server calls nobody, so it cannot tell you, and the project cannot either. Watch this
repository's [releases](https://github.com/khairan-app/khairan-server/releases)
([feed](https://github.com/khairan-app/khairan-server/releases.atom)) and
[security advisories](https://github.com/khairan-app/khairan-server/security/advisories)
(`SECURITY.md` says how). `khairan-server version`
gives the date of the sources it was built from, and the administration pages show the version and
that date. To have those pages tell the administrators when the date is far back, add:

```toml
[version]
old_after_days = 180
```

When you build from an archive without its Git history, set `SOURCE_DATE_EPOCH` to the date of the
sources, in seconds: without it the build has no date.

## 7. Restore

A restore fills an **empty** data directory: it never writes over one. It brings the server back as it
was at the backup, so people removed since can read again, accounts closed since are open again, names
erased since are back and meetings withdrawn since are back. **Ask the owners of the projects to look at their members and
meetings.** Meetings shared since are gone, from the computers that fetched them too. Every computer
is signed out.

```sh
docker compose rm --stop --force server
# This deletes the server's data. Keep a backup of it first if in doubt.
docker volume rm khairan_data
docker compose run --rm server restore /backup/<date> --config /etc/khairan-server/config.toml
docker compose up -d
```

With the binary alone: stop the server, move `/var/lib/khairan-server` aside, make it again as in
section 2, then `restore`, and start.

## 8. What the log says

The log is standard error (`docker compose logs server`): one JSON object a line, with `time` (UTC),
`level` (`info`, `warn` or `error`) and `event`. No line holds a name, an address of a person, a
title or a token. The server keeps no log file: keeping and rotating them is your host's.

```json
{"time":"2027-03-05T09:00:00.123Z","level":"info","event":"request","method":"GET","route":"/api/v1/sync","status":200,"duration_ms":4}
```

| `event` | What it means, and what to do |
|---|---|
| `listening` | The server is up: `address`, `public_url` |
| `metrics_listening` | The metrics are served on `address` (section 9) |
| `start_failed` | It did not start: `why`. Fix it, or run `check-config` |
| `request` | One per request: `method`, `route` (the pattern, `null` for none), `status`, `duration_ms`. `error` when the status is 5xx, and `fault` says what the server could not do. `rule`, when a share or an update was refused: see below |
| `sign_in_not_started`, `sign_in_not_completed` | `why`: the provider could not be read or reached, refused, or what it sent did not pass. Check the registration (section 1), the authorities (section 3), and `identity_provider.other_hosts` |
| `directory_not_asked` | `why`: the provider did not renew a sign-in (unreachable, refused, or a token that did not pass). One person: they left or lost access. Everybody: check the provider, its keys and the client secret, within the day |
| `sign_in_ended` | The provider's refusal, or its silence for a day, ended a device or a browser's session |
| `sign_in_refused` | Somebody came back from the provider to a sign-in their browser did not start, or too late; or pressed on a page already answered, left more than five minutes, or that was not this server's |
| `request` with a `fault` about room or a storage limit | A share was refused (`409`): the fault says which limit, or that the disk is short |
| `limit_reached` | Somebody, or a script, went past `limit` (one line a window): `person` or `device` says who. One person often: look at their computers. `sign_in_starts` from a whole company: the proxy is not declared. `sign_ins`: one person signed in more than 10 times in a minute or 100 in a day, which a script does. `uploads`, `uploads_in_progress`: one person sends many files. `uploads_reading_time`: theirs are very slow to check, which the app does not make: look at what sends them. `events_written`: what one person shared and moved in a day wrote 200,000 events in the log, which a project of 2,000 meetings updated eighty times does not: look at what sends them. `uploads_memory`, `uploads_reading`: the server had too many files in hand and asked `person` to come back (`503`), who may not be the cause; if it lasts, look for who sends many, or has `uploads_reading_time` |
| `connection_refused` | With `reverse_proxy.addresses`, something that is not listed connected (`family`: `ipv4` or `ipv6`). If nobody can reach the server, it is your proxy: list its address, in that family (section 3). One line a minute at most |
| `forwarded_address_ignored` | A proxy that is not in `reverse_proxy.addresses` sent `X-Forwarded-For`. Put its address there; until then everybody behind it shares one sign-in limit |
| `team_settings_loaded` | The team settings were read. `excluded_titles`: how many words of `privacy.excluded_titles` are in effect. Zero when you wrote some: look at the spelling of the key (section 3) |
| `database_updated` | An update changed the schema (section 6) |
| `update_copy_removed` | 30 days passed since an update |
| `update_copy_not_removed` | `fault`: often the rights of the data directory |
| `audit_log_broken` | The event number `seq` does not fit: the log was changed or damaged. Compare with your exports, and find who reached the host |
| `audit_log_not_looked_after` | `fault`: often a full disk, free some room |
| `panic` | A bug at `file`, `line`: report it, privately if it looks like a security one |

**`rule`**, why a meeting, a whole project or a move was not taken. One meeting at fault refuses the project it came with. Nothing of it was kept, and the line never says what it held. The app is
told why:

| `rule` | Why |
|---|---|
| `excluded_title`, `transcript_forbidden` | Your own rules (section 3). Often, after a change of them: computers that have not received it yet |
| `confidential`, `transcript_not_ticked`, `unexpected_content`, `another_meeting`, `not_a_project` | The app never sends such a file. Once: look at that computer's version. Often: somebody makes files by hand |
| `newer_format` | The app is newer than this server: update the server |
| `clock_ahead` | The clock of that computer, or of the server, is wrong by more than 5 minutes, or by years |
| `too_large`, `protected`, `invalid` | Over `max_file_bytes`, with a password, or not a file the server can read |
| `storage_full` | A storage limit, or the disk: `fault` says which |
| `outdated`, `conflict`, `archived`, `limit_reached`, `forbidden`, `not_found`, `not_yours`, `not_shared` | Ordinary answers: an older version, a project that is archived or full, a right that is not there |

A change to a rule of the configuration is in the audit log, not only here: when the server starts
with another value than the last time for `transcripts_allowed`, `min_sync_interval_s`,
`project_creators`, `allowed_groups`, `admin_group`, `retention_days`, `sign_in_days`,
`max_file_bytes` or one of the three storage limits, or when the team settings handed out are added, removed or changed, it writes one event for
each. Lowering `retention_days` is written before the older events are deleted.

## 9. Health and metrics

- `GET /healthz` answers `ok` while the process answers. The image's health check asks it:
  `docker compose ps` says `unhealthy` when it does not.
- `GET /readyz` answers `ok` when the server can also work (database, shared files, free room), and
  `503` when it cannot. Point your monitoring at it, through the proxy or from the computer itself. Do not let a proxy stop sending requests on a
  `503`: a server short of room still serves reads.

Metrics are off by default. To have them, add to the configuration:

```toml
[metrics]
listen = "127.0.0.1:9090"
```

`GET /metrics` on that address answers in Prometheus's text form. It asks for no sign-in and is plain
HTTP: leave it on loopback, or write an address that only your monitoring reaches (in a container,
one of the internal network, never a published port). The counts start again with the server.

| Metric | Use |
|---|---|
| `khairan_requests_total{route,status}` | See what is asked and how often it fails |
| `khairan_request_duration_seconds{route}` | See what became slow |
| `khairan_sign_ins_refused_total` | Notice a registration that refuses people, or somebody trying |
| `khairan_limits_reached_total{limit}` | See which limit people or a script run into |
| `khairan_shares_refused_total{rule}` | See which rule refuses meetings (section 8), and notice files made by hand |
| `khairan_database_bytes`, `khairan_files_bytes` | Plan the disk and the backups |
| `khairan_free_bytes` | Alert before the reserve of 1 GiB is reached |
| `khairan_stored_bytes` | What the storage limits count: the shared files, each meeting's own |
| `khairan_stored_limit_bytes` | Alert before the limit of the server is reached; absent when none is set |
| `khairan_last_backup_timestamp_seconds` | Alert when backups stopped; absent until one was made |
| `khairan_audit_chain_intact` | Alert on `0`: the audit log did not verify |
| `khairan_audit_chain_checked_timestamp_seconds` | Know how old that answer is (checked at start and daily) |
