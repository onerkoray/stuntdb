# Roadmap

Each phase closes only when its gate passes.

| Phase | Scope | Gate |
| --- | --- | --- |
| **v0.1 Core** | PostgreSQL and SQLite; roots with `where`/`limit`; parent and child closure; cycles, self references, composite and virtual keys; keyed HMAC masking with format-preserving rules; rules carried along foreign keys; TOML; JSON report | Zero dangling foreign keys on the sample schemas in CI |
| **v0.2 Proof** | Certificate: referential integrity, leak scan (keyed Bloom filter of source PII checked against every target cell), k-anonymity of quasi-identifiers, format validity, cross-table consistency, distribution drift; non-zero exit above thresholds; PII detection from column names and samples; sequence and identity reset on the target | Every PII value planted in the fixture is caught by the leak scan |
| **v0.3 Reach** | MySQL, MariaDB and SQL Server; cross-engine copies with schema creation; incremental refresh through trueup diff and plan | Conformance suite green across all five engine pairs |
| **v0.4 Launch** | Browser build on stunt.korayoner.dev (SQLite file in, masked slice out); GitHub Action; docs site; migration guide from Neosync | Show HN |
