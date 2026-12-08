# Stunt

**Production-shaped data, without production data.**

Stunt copies a small, referentially complete slice of a production database into a test or development database, and masks the personal data on the way. Every foreign key in the copy points somewhere. Every masked value is the same in every table, every run and every database, so joins and test fixtures keep working. Nothing personal leaves production.

[Türkçe](README.tr.md)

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
| Machine-readable report naming the key, never containing it | yes | no | no |
| Writes through a planner that orders inserts and defers constraints | yes ([trueup](https://github.com/onerkoray/trueup)) | partly | n/a |

Stunt is built on [trueup](https://github.com/onerkoray/trueup), the database diff and sync engine: its connectors read under one snapshot, its planner orders the writes. The proof certificate (no surviving source PII, k-anonymity, format validity) is the next milestone; see the [roadmap](ROADMAP.md).

## Install

```console
cargo install --git https://github.com/onerkoray/stuntdb stunt-cli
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
| `email` | `elif.kaya.3fa91c@example.com` |
| `first_name`, `last_name`, `full_name` | names from a built-in list |
| `digits` | every digit replaced, format kept: `+90 (532) 555-01 23` → `+94 (170) 822-63 07` |
| `luhn` | `digits`, then a valid Luhn check digit (card numbers, many national IDs) |
| `iban` | country kept, the rest replaced, check digits recomputed |
| `hash`, `hash:<n>` | hex digest (text) or a 53-bit number (integers) |
| `const:<text>`, `null`, `keep` | fixed text, NULL, unchanged |

NULL stays NULL. The same input under the same rule and key always gives the same output, in any table. Masking `customer.id` masks `orders.customer_id` the same way: rules travel along foreign keys, declared and configured, and two different rules on one join are refused.

**Target.** The target schema must exist (`pg_dump --schema-only` is enough). Stunt refuses to write into tables that already hold rows unless you pass `--append`. `--script out.sql` writes the inserts as a reviewable script instead, `--dry-run` reads and masks without touching a target.

## Engines

PostgreSQL and SQLite, in any direction, in this release. MySQL, MariaDB and SQL Server are supported by trueup and arrive in v0.3 after the cross-engine conformance suite covers them.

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
  ]
}
```

`key_id` names the key without revealing it, so you can tell whether two copies were masked alike.

## License

Apache-2.0.
