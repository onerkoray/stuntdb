# Stunt

<!-- project-logo -->
<img src="brand/logo.svg" alt="Stunt logo" width="72">

[![stunt-cli on crates.io](https://img.shields.io/crates/v/stunt-cli)](https://crates.io/crates/stunt-cli)

**Production-shaped data, without production data.**

Stunt copies a small, referentially complete slice of a production database into a test or development database, and masks the personal data on the way. Every foreign key in the copy points somewhere. Every masked value is the same in every table, every run and every database, so joins and test fixtures keep working. Stunt runs where you run it and sends data nowhere but the target you name.

[Türkçe](README.tr.md)

[Cite v0.6.0](CITATION.cff) · [DOI 10.5281/zenodo.25832455](https://doi.org/10.5281/zenodo.25832455)

```console
$ export STUNT_KEY=...            # masking key, kept in your secret store
$ stunt run -c stunt.toml --report report.json
        13  public.assignment
         3  public.department
        15  public.employee
         2  public.project
        33  rows in 4 table(s), 5 read(s)
wrote 33 row(s) to postgres://dev@localhost/app
```

## Why another one

| | Stunt | Typical subsetter | Typical masker |
| --- | --- | --- | --- |
| Follows foreign keys up and down from a `WHERE` | yes | yes | no |
| Cycles, self references, composite and undeclared keys | yes | partly | n/a |
| Masking consistent across tables and runs (keyed HMAC) | yes | rarely | often per run |
| A rule on a key is carried to every column referencing it | yes | no | no |
| Format-preserving: digits, Luhn, IBAN check digits | yes | no | partly |
| Certificate gating the write: leaks, unmasked PII, k-anonymity, drift | yes | no | no |
| Machine-readable report naming the key, never containing it | yes | no | no |
| Writes through a planner that orders inserts and defers constraints | yes ([trueup](https://github.com/onerkoray/trueup)) | partly | n/a |

Before anything is written, Stunt measures the copy and issues a **certificate**: no dangling keys, no masked source value surviving anywhere (even inside free text), no unmasked column that looks personal, k-anonymity of the quasi-identifiers you name, valid formats, consistent masks, distributions kept. If a check fails, nothing is written and the exit code is 3, so a CI job stops the copy before it spreads.

Coming from Neosync? See [docs/migrating-from-neosync.md](docs/migrating-from-neosync.md).

Stunt is built on [trueup](https://github.com/onerkoray/trueup), the database diff and sync engine: its connectors read under one snapshot, its planner orders the writes.

## Install

Get the archive for your platform from the [latest release](https://github.com/onerkoray/stuntdb/releases/latest). Check the adjacent `.sha256` file before extracting, then run `stunt --version` to verify the install.

Install the `stunt` command from crates.io with Rust 1.89 or later.

```console
cargo install --locked stunt-cli --version 0.6.0
stunt --version
```

## Configure

```toml
source = "postgres://reader@prod/shop"
target = "postgres://dev@localhost/shop"

[[root]]                     # where the slice starts
table = "customer"
where = "country = 'TR'"     # SQL in the source's dialect
limit = 500                  # lowest primary keys first

[[root]]
table = "currency"           # no where: every row

[follow]
children = 1                 # customers come with their orders
skip = ["audit_log"]         # never entered as children

[[reference]]                # a relation the schema does not declare
table = "payment"
columns = ["customer_ref"]
ref_table = "customer"
ref_columns = ["id"]

[mask]
key_env = "STUNT_KEY"

[mask.columns]
"customer.email" = "email"
"customer.full_name" = "full_name"
"customer.phone" = "digits"
"payment.card" = "luhn"
"payment.iban" = "iban"
```

**How the slice grows.** Root rows are read with your `where` and `limit`. Parents of every chosen row are always added, up to the top, so no foreign key breaks. Children of the roots are added `children` levels down. A NULL foreign key references nothing and pulls nothing in.

**Masking rules.**

| Rule | Result |
| --- | --- |
| `email`, `email:<n>` | `elif.kaya.3fa91c@example.com`; `n` (6 to 32, default 6) hex characters of tag. Use `email:12` on a unique column of more than about 100,000 rows: six characters collide past half a million |
| `first_name`, `last_name`, `full_name` | names from a built-in list |
| `digits` | every digit replaced, format kept: `+90 (000) 000-01 23` → `+94 (170) 822-63 07` |
| `luhn` | `digits`, then a valid Luhn check digit (card numbers, many national IDs) |
| `iban` | country kept, the rest replaced, check digits recomputed |
| `tckn` | a valid Turkish identity number (T.C. Kimlik No), both check digits correct |
| `hash`, `hash:<n>` | hex digest (text) or a 53-bit number (integers) |
| `const:<text>`, `null`, `keep` | fixed text, NULL, unchanged |

NULL stays NULL. The same input under the same rule and key always gives the same output, in any table. Masking `customer.id` masks `orders.customer_id` the same way: rules travel along foreign keys, declared and configured, and two different rules on one join are refused.

A worked configuration for a public sample database, with what the certificate caught while writing it, is in [`examples/chinook`](examples/chinook/README.md).

## Certificate

```toml
[certificate]
k = 5                                         # smallest group size
quasi_identifiers = ["customer.postcode", "customer.birth_year", "customer.gender"]
max_below_k = 0.0                             # share of rows allowed in smaller groups
distribution = ["customer.country", "orders.status"]
max_drift = 0.25                              # total variation distance
unmasked_pii = "fail"                         # or "warn"
not_pii = ["product.support_email"]           # looks personal, is not
public = ["track.title", "artist.name"]       # public catalogue text, not leak-scanned
```

| Check | Fails when |
| --- | --- |
| `referential_integrity` | a foreign key, declared or configured, points at a row the copy lacks |
| `leak_scan` | a masked source value appears anywhere in the copy, as a whole cell or inside text; columns listed in `public` are skipped and named in the summary |
| `unmasked_pii` | an unmasked column looks personal by name or by its values (e-mail, phone, Luhn-valid card, IBAN, TCKN) |
| `k_anonymity` | more than `max_below_k` of rows share their quasi-identifiers with fewer than `k - 1` others |
| `format_validity` | a masked card, IBAN, identity number or e-mail fails its own validation |
| `consistency` | one source value got two different masks under one rule |
| `distribution` | a listed column's value shares drift more than `max_drift` from the source |
| `uniqueness` | two rows of a primary key or unique constraint got the same mask (the target would refuse them); suggests a longer rule such as `email:12` or `hash:32` |

```console
$ stunt run -c stunt.toml --certificate cert.json
      pass  referential_integrity: 1210 reference(s) over 9 foreign key(s) checked
      FAIL  leak_scan: 4120 text cell(s) checked against 1500 masked source value(s)
            public.audit_log.note: holds masked source values (3)
      FAIL  unmasked_pii: 41 unmasked column(s) inspected by name and value
            public.customer.phone: unmasked; looks like phone numbers (500)
stunt: certificate failed (leak_scan, unmasked_pii); nothing was written.
```

The leak scan never holds source values: it keeps keyed digests of the masked originals and looks the copy's cells up among them. Values with a digit or an `@` (addresses, numbers) are also looked for inside longer text, ignoring the separators people vary (`+90 (000) 000-00-06` in a note matches `+90 000 000 0006`); plain words are matched only as whole cells, so a common word cannot raise a false alarm. `--ignore-certificate` writes anyway; the certificate is still recorded in the report.

## Target

The target schema must exist (`pg_dump --schema-only` is enough), or pass `--create-schema`. Stunt refuses to write into tables that already hold rows unless you pass `--append`. `--script out.sql` writes the inserts as a reviewable script instead, `--dry-run` reads, masks and certifies without touching a target. On PostgreSQL, serial and identity sequences are moved past the copied keys in the same transaction, so the application's next insert does not collide with a copied row.

## Engines

PostgreSQL, MySQL, MariaDB, SQL Server and SQLite, in any direction: every one of the 25 ordered pairs is tested in CI on a schema with a foreign-key cycle, a self reference and a composite key. PostgreSQL and SQLite defer the cycle's constraints; MySQL, MariaDB and SQL Server cannot, so Stunt switches their checks off around the inserts and back on after them (SQL Server re-validates every constraint as it does). The target schema can exist already, or `--create-schema` creates the missing tables from the source: PostgreSQL to PostgreSQL and SQLite to SQLite keep the source's types; other pairs map each column to the target's nearest type, keeping lengths, precision and scale where the source catalog records them. Primary keys, unique constraints and foreign keys are recreated (deferrable where the target can defer); defaults, checks, indexes, triggers and identity properties are not, and generated columns are left out because their values would derive from unmasked inputs. Both modes are tested across all 25 pairs: 50 runs.

## Large databases

Measured on a synthetic PostgreSQL 16 database of 16 million rows (1M customers, 5M orders, 10M order items, 10k products), in one 2-core cloud container, warm cache, best of three: To measure it yourself: `bench/generate.sql` builds the same database (every value is a function of its row number, about seven minutes and 1.7 GB) and `bench/run.sh` repeats each run below.

| Run | Rows | Time | Peak memory |
| --- | ---: | ---: | ---: |
| 1,000 `orders` (`limit = 1000`) and their slice, to SQLite | 6,068 | 0.15 s (0.4.0: 6.6 s) | 18 MB (0.4.0: 1.9 GB) |
| 10,000 customers of one country, `children = 2`, masked, dry run | 160,401 | 3.3 s (0.4.0: 5.5 s) | 143 MB |
| the same, written to SQLite | 160,401 | 4.0 s | 190 MB |
| the same, written to PostgreSQL | 160,401 | 10.3 s | 186 MB |
| `--refresh` of that PostgreSQL copy, nothing changed | 0 writes | 4.1 s | 143 MB |

The first run after the database starts is slower (83 s for the dry run above) while PostgreSQL reads the indexes from disk.

A root's `limit` is applied in the database, so the cost follows the slice, not the table. Rows are then read by key in batches of 400; masking costs almost nothing beside the reads (a run without rules takes the same time). Index the foreign-key columns the slice follows: every child read is a lookup on them.

## Refresh

```console
$ stunt run -c stunt.toml --refresh
refresh: 2 insert(s), 1 update(s), 3 delete(s), 482 row(s) unchanged
wrote 6 row(s) to postgres://dev@localhost/shop
```

`--refresh` updates an earlier copy in place instead of refusing a non-empty target: rows that joined the slice are inserted, rows that left it deleted, changed rows updated in the columns that changed, in one transaction ordered by the foreign keys. Masks are deterministic, so a source row that did not move masks to the same values and costs nothing; the refreshed copy is identical to a fresh one (tested), and a refresh with nothing to do writes nothing in every one of the 50 engine-pair runs. Use the same masking key as the first copy, or every masked row reads as changed.

## Report

`--report report.json` records what was copied and masked:

```json
{
  "format": "stunt.report/1",
  "key_id": "9c1f2e0a77b3",
  "tables": [{ "table": "public.customer", "rows": 500 }],
  "masked": [
    { "table": "public.customer", "column": "email", "rule": "email", "values": 500 },
    { "table": "public.orders", "column": "customer_id", "rule": "hash", "carried_from": "public.customer.id", "values": 1210 }
  ],
  "certificate": { "format": "stunt.certificate/1", "passed": true, "checks": [ ... ] }
}
```

`key_id` names the key without revealing it, so you can tell whether two copies were masked alike.

## In the browser

[stunt.korayoner.dev](https://stunt.korayoner.dev) runs the same code compiled to WebAssembly with SQLite: drop a SQLite file, write a `stunt.toml`, keep a key, and download the masked, certified copy. The page shows each certificate check, how many rows of each table the slice kept, and the first rows with masked values beside their source values, so the masks can be checked before the copy is used. Nothing is uploaded; the page's content security policy forbids it. The synthetic example shows a full run.

## GitHub Action

```yaml
- uses: onerkoray/stuntdb@v0.5.0
  with:
    config: stunt.toml
    args: --create-schema
  env:
    STUNT_KEY: ${{ secrets.STUNT_KEY }}
    STUNT_SOURCE: ${{ secrets.STUNT_SOURCE }}
    STUNT_TARGET: ${{ secrets.STUNT_TARGET }}
```

The action installs a release for the runner (Linux x64, macOS arm64 or x64, Windows x64), verifies its SHA-256, runs `stunt run`, puts Stunt's output in the job summary and exposes `exit-code`, `certificate` and `report` (paths of the JSON files). A failed certificate exits 3 and fails the step before anything is written. Keep the key and connection URLs in secrets and pass them as environment variables, never in `args`.

## Data protection (KVKK, GDPR)

A masked copy is **pseudonymised, not anonymous**: whoever holds the key can recompute the mask of a known value, and unmasked columns may still single people out. It remains personal data, and every certificate says so in its `classification`. Stunt sends no telemetry and writes nowhere but the target you name; the key never appears in reports, certificates or error messages.

Read [docs/privacy.md](docs/privacy.md) (GDPR) or [docs/kvkk.md](docs/kvkk.md) (KVKK, Türkçe) before copying production data, and [SECURITY.md](SECURITY.md) to report a problem. These documents are not legal advice.

## License

Apache-2.0.
