# Changelog

## Unreleased

### Changed

- The page follows the korayoner.dev site kit (scripts/kit/): one head with canonical address, theme colours, a favicon set (SVG, ICO, 96 px PNG, touch icon) and a social card (og.png); the family logo tile; a footer with the licence, the source and the other projects. CI checks that the page still matches the kit.

## 0.6.0

- `[certificate] public = ["table.column", …]`: columns of public reference text that the leak scan skips, so a catalogue title that happens to equal a masked name does not fail the copy. The certificate's leak-scan summary names every skipped column.
- `examples/chinook/`: a worked configuration for the Chinook sample database (customers in Brazil, Canada and the USA with their invoices; 2,600 of 15,607 rows; all eight checks pass), with the two failed versions explained. A CI job runs it against Chinook at a pinned commit and checksum.
- **The browser page is a workspace.** After a run it shows the certificate verdict and every check with what it proves, rows kept against the source per table, masked columns, and the first rows of each table with masked values beside their source values (shown only on the device; the copy holds only the masks). The configuration can be edited and run again with the same key. Light and dark themes; Inter and JetBrains Mono are served with the page. The WebAssembly outcome gains `sourceRows` and `preview`.
- `bench/`: the generator and script behind the README's *Large databases* table. The generator rebuilds the measured database row for row.

## 0.5.0

- Root `limit` is applied in the database (`LIMIT` / `TOP` over the key order) instead of after reading the table: `orders limit 1000` on a 5-million-row table went from 6.6 s and 1.9 GB to 0.15 s and 18 MB.
- Key reads use `IN` lists (trueup): a 160,000-row slice of a 16-million-row database reads in 3.3 s instead of 5.5 s. Measured numbers are in the README.
- `email:<n>`: 6 to 32 hex characters of tag; `email` is still 6, so earlier masks are unchanged. Six characters collided around 500,000 rows in the benchmark and the target refused the copy.
- New certificate check `uniqueness`: masks that would collide on a primary key or unique constraint fail the certificate before anything is written, naming the column and a longer rule. The certificate now has eight checks.
- `--create-schema` keeps MySQL, MariaDB and SQL Server lengths, precision and scale (trueup now records declared types), so `varchar(80)` no longer becomes unbounded text across engines.

## 0.4.0

- Browser build (`stunt-wasm`, `web/`): subset, mask and certify a SQLite file in WebAssembly and download the masked copy; nothing leaves the machine. Deployed by `pages.yml` after a Node smoke test. The connector features are now split so the browser build carries SQLite only.
- GitHub Action (`uses: onerkoray/stuntdb@…`): installs a verified release for the runner, runs `stunt run`, writes the job summary and exposes the exit code, certificate and report paths. Tested in CI on Linux, macOS and Windows with synthetic SQLite data.
- Guide for moving from Neosync (`docs/migrating-from-neosync.md`); every TOML block in the docs is parsed by a test.

## 0.3.0

- `--refresh`: updates an earlier copy in place with only the difference (inserts, column-level updates, deletes) in one foreign-key-ordered transaction, compared the way trueup compares rows. A refreshed copy equals a fresh one; with nothing changed, every engine pair refreshes to zero writes. The report gains a `refresh` section.

- `--create-schema`: creates source tables missing from the target. Same-engine PostgreSQL and SQLite keep the source's types; other pairs map logical types, keeping recorded lengths, precision and scale. Keys, unique constraints and foreign keys (deferrable where possible) are recreated; generated columns are left out and never copied, since they derive from unmasked inputs. Works with `--script`. Conformance now runs every pair twice, into a hand-made and a created schema: 50 runs.
- `target_schemas`: where to look for target tables; defaults to `schemas` on the same engine, else the target's default schema.

- MySQL, MariaDB and SQL Server as sources and targets. Cross-engine conformance covers all 25 ordered pairs of the five engines in CI.
- Data protection: every certificate records a `classification` (`pseudonymised`, `masked_without_key`, `not_masked`) and Stunt prints it after each run; a copy is never labelled anonymous. New `docs/kvkk.md` (Türkçe), `docs/privacy.md` and `SECURITY.md`. Mask errors no longer quote the value they failed on. Test phone numbers moved to an unused `000` range.
- Foreign-key cycles on engines that cannot defer: checks are switched off around the inserts and back on after them; SQL Server re-validates each constraint (`WITH CHECK`). Also applied in `--script`.

## 0.2.0

- Certificate (`stunt.certificate/1`), computed before anything is written: referential integrity, leak scan over keyed digests (whole cells, and inside text for values with a digit or `@`, separators ignored), unmasked personal data by column name and values, k-anonymity of quasi-identifiers, format validity of masked values, mask consistency, distribution drift against source value counts.
- A failing certificate writes nothing and exits with code 3; `--ignore-certificate` overrides, `--certificate FILE` writes it alone, the report embeds it. `[certificate]` sets thresholds; `unmasked_pii = "warn"` and `not_pii` relax detection.
- New rule `tckn`: valid Turkish identity numbers. Validators for Luhn, IBAN, TCKN and e-mail are public in `stunt_mask::check`.
- PostgreSQL serial and identity sequences are moved past the copied keys in the write transaction (and in `--script`).

## 0.1.0 (not tagged; shipped in 0.2.0)

- `stunt run`: reads a subset from roots (`where`, `limit`), follows parents to the top and children `follow.children` levels down, skips listed tables, honours `[[reference]]` keys the schema does not declare.
- Masking with a keyed HMAC: `email`, names, `digits`, `luhn`, `iban`, `hash`, `const`, `null`. Rules on key columns are carried to every referencing column; conflicting rules on one join are refused.
- Writes through trueup's planner (foreign-key order, deferred cycles, identity columns), or `--script` for a reviewable SQL file, or `--dry-run`.
- Refuses non-empty target tables unless `--append`.
- `--report` JSON with row counts, masked columns and the key's public id.
- PostgreSQL and SQLite.
