# Security policy

## Reporting a vulnerability

Report vulnerabilities privately through GitHub's [private vulnerability reporting](https://github.com/onerkoray/stuntdb/security/advisories/new). Do not open a public issue, and **never include real personal data** in a report: reproduce with synthetic data.

You will get an acknowledgement within 7 days. Fixes are released as patch versions and announced in the advisory and the changelog.

## In scope

- A masked source value surviving in a copy while the certificate passes.
- The masking key, or a source value, appearing in a report, certificate, script header or Stunt error message.
- A mask that can be reversed or linked to its source value without the key.
- Writes to anything other than the configured target.

## Supported versions

The latest minor release receives fixes.

## Handling data safely

See [docs/privacy.md](docs/privacy.md) (English) and [docs/kvkk.md](docs/kvkk.md) (Türkçe, KVKK).
