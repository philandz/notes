# notes

Markdown notes of the Philandz Life OS (plan M7). gRPC on `50112`, health on
`http://127.0.0.1:9112/health`. Reached from outside through the gateway at `/api/notes`.

## Run

```bash
cp .env.example .env   # DATABASE_URL, IDENTITY_GRPC_URL
cargo run              # applies ./migrations (shared _sqlx_migrations, versions 202612024xxxxx)
cargo test             # integration tests need DATABASE_URL, they are skipped without it
```

Needs the sibling checkouts `../protobuf` and `../libs` (build.rs prefers them).

## Rules

- **Org scope.** Every call resolves the caller in the org through identity `GetOrgRole`: not a
  member → 404; module `notes` off → `FAILED_PRECONDITION`.
- **Rights (ADR-0001).** Every member reads every note of the org and creates notes; the author
  and owner/admin edit, restore and delete.
- **Optimistic saves.** Each save bumps `version`; send the version you edited as
  `expected_version` and a save over someone else's newer one is refused with `ABORTED`. A save
  that changes nothing keeps the version.
- **Versions.** A save keeps the state it replaces when another person made that state or the
  last kept version is 10 minutes old (autosave makes checkpoints); restoring always keeps the
  replaced state. 50 versions are kept per note.
- **Tags** are trimmed, lose a leading `#`, and are matched without case. **Links** point at
  planner tasks, dates, projects and events, finance budgets and focus habits; their ids are not
  checked across services. List by link with `link_kind` + `link_id`.
- Export (one note as `.md`, or several in one file) is done by the web app.
