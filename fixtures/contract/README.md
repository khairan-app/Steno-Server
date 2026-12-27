# Contract fixtures

Each file is one exchange between the app and a company server, as section 13 of the app's
`docs/contracts.md` says it: a made-up request and the whole answer. This server's tests play them
against the real service (`crates/khairan-server/tests/contract.rs`); the app plays them against its
client. **A change of these files is a change of the contract**: it goes with a pull request in the
app repository.

## Format

```json
{ "about": "the case, in a sentence",
  "request": { "method": "GET", "path": "/api/v1/me", "headers": { "authorization": "Bearer {access_token}" } },
  "answer": { "status": 200, "headers": { "content-type": "application/json" }, "body": { } } }
```

- Header names are in lower case. A request body of `application/x-www-form-urlencoded` is written as
  its fields. A JSON body is written as JSON, any other body as text, and `null` is no body.
- `request.headers` are those that matter. `answer.headers` are those the app may read
  (`content-type`, `etag`, `location`, `retry-after`, `www-authenticate`, and where it matters
  `cache-control` and `content-length`); the others are not listed.
- `{name}` stands for what changes at each run. Within a file, one name is one value; two files
  share nothing. The end of a name says its shape: `_id` a UUID, `_at` an RFC 3339 time in UTC with
  or without milliseconds, `_etag` an `ETag` header with its quotes, anything else a string the
  server or the identity provider chooses.
- Everything else is exact. `message` is for the server's operator: the app never shows it.
- The world is made up: Orbis, at `khairan.orbis.example`. In `meeting-file.json` the body stands for
  a `.khairan` file, and the server here stored it without reading it.

## What is not here yet

- **Upload** (`PUT /projects/{id}/file`, `PUT /projects/{id}/meetings/{share_id}`,
  `PUT /meetings/{entry}/file`) is not built: it waits for the `.khairan` reader (#22). No upload
  file, and none of its refusals: `conflict`, `outdated`, `archived`, `not_shared`, `invalid_file`,
  `unsupported_format`, `protected_file`, `confidential`, `excluded_title`,
  `transcript_forbidden`, `clock_ahead`.
- **The template** (`GET /projects/{id}/file`), which the server writes from a shared project file,
  and **the move** (`POST /meetings/{entry}/move`) are not built either.
- `unavailable` (503): nothing under `/api/v1` answers it today.
- Running the app's command line against this server waits for the app's side (#50).

## Writing them again

```bash
KHAIRAN_WRITE_FIXTURES=1 cargo test -p khairan-server --test contract
```

Never in CI. Read the diff before committing it.
