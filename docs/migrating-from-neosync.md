# Moving from Neosync to Stunt

Neosync's repository has been archived. If you used it to hydrate test or CI databases with subsetted, anonymised production data, this page maps its concepts to Stunt's. Stunt is a single binary with a TOML file: there is no server, worker or UI to run.

## Concepts

| Neosync | Stunt |
| --- | --- |
| Source and destination connections | `source` and `target` in `stunt.toml`, or `STUNT_SOURCE` and `STUNT_TARGET` |
| Sync job | one `stunt run`; schedule it with cron or CI |
| Subset: a `WHERE` clause on a table | `[[root]]` with `table`, `where` and an optional `limit` |
| "Subset by foreign key" | always on: parents of every chosen row are followed to the top; children of roots are followed `[follow] children` levels down |
| Virtual foreign keys | `[[reference]]` with `table`, `columns`, `ref_table`, `ref_columns` |
| Column transformers | `[mask.columns]`, one rule per column (table below) |
| Passthrough | leave the column out of `[mask.columns]`, or `keep` |
| Null | `null` |
| A fixed default value | `const:<text>` |
| Transformed primary key with passthrough on the foreign key side | not needed: a rule on a key is carried to every referencing column automatically, declared or virtual |
| Initialising the destination schema | `--create-schema` |
| Re-running a job into a populated destination | `--refresh` (writes only the difference) or `--append` |

## Transformers to rules

Stunt has fewer rules than Neosync had transformers, on purpose: every rule is deterministic under your key, so the same value masks the same way in every table, every run and every database.

| What the transformer did | Stunt rule |
| --- | --- |
| Generate or transform an e-mail address | `email` |
| Generate a first, last or full name | `first_name`, `last_name`, `full_name` |
| Transform a phone number, postcode or other digit string, keeping its shape | `digits` |
| Generate a card number | `luhn` (valid check digit, input length and format kept) |
| Hash a value | `hash` or `hash:<length>` |
| Custom JavaScript transformers | not supported; open an issue with the case |

## What Stunt adds

- **A certificate before anything is written.** Referential integrity, a leak scan for masked source values (including inside free text), unmasked columns that look personal, k-anonymity of the quasi-identifiers you name, format validity, consistency, uniqueness of masked keys and distribution drift. A failed check writes nothing and exits 3. See the README.
- **Five engines, any direction.** PostgreSQL, MySQL, MariaDB, SQL Server and SQLite; all 25 ordered pairs are tested in CI.
- **Refresh.** `--refresh` compares the new masked slice with the existing copy and writes only inserts, changed columns and deletes.

## A converted job

A Neosync job that subset `users` to one region, followed foreign keys, masked e-mail and name and declared a virtual foreign key from `payments.user_ref` to `users.id` becomes:

```toml
source = "postgres://reader@prod.example/app"
target = "postgres://dev@localhost/app"

[[root]]
table = "users"
where = "region = 'eu-west'"
limit = 1000

[follow]
children = 1

[[reference]]
table = "payments"
columns = ["user_ref"]
ref_table = "users"
ref_columns = ["id"]

[mask.columns]
"users.email" = "email"
"users.full_name" = "full_name"
```

```console
$ export STUNT_KEY=...   # from your secret store
$ stunt run -c stunt.toml --create-schema --report report.json
```

Before copying production data, read [privacy.md](privacy.md): a masked copy is pseudonymised, not anonymous, and remains personal data.
