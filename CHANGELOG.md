# Changelog

## 0.1.0 (unreleased)

- `stunt run`: reads a subset from roots (`where`, `limit`), follows parents to the top and children `follow.children` levels down, skips listed tables, honours `[[reference]]` keys the schema does not declare.
- Masking with a keyed HMAC: `email`, names, `digits`, `luhn`, `iban`, `hash`, `const`, `null`. Rules on key columns are carried to every referencing column; conflicting rules on one join are refused.
- Writes through trueup's planner (foreign-key order, deferred cycles, identity columns), or `--script` for a reviewable SQL file, or `--dry-run`.
- Refuses non-empty target tables unless `--append`.
- `--report` JSON with row counts, masked columns and the key's public id.
- PostgreSQL and SQLite.
