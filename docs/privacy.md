# Stunt and data protection law

> This is not legal advice. It explains what Stunt does and does not do, and where it stands under the GDPR and Türkiye's KVKK (Law No. 6698). Whether your own processing is lawful is yours to assess as the controller.

[Türkçe, KVKK ayrıntılarıyla](kvkk.md)

## In short

- Stunt is a **tool**, not a controller or processor. Whoever runs a copy is the controller of that processing.
- Stunt reads **only from the source you give it and writes only to the target you give it**. It sends nothing anywhere else: no telemetry, no usage statistics, no remote logging.
- A masked copy is **pseudonymised, not anonymous.** While the masking key exists, the mask of a known value can be recomputed (GDPR Art. 4(5)); unmasked columns may also single people out. The copy therefore **remains personal data** (GDPR Recital 26; KVKK and its deletion and anonymisation regulation, Art. 10).
- The certificate measures leaks, unmasked personal data and re-identification risk before anything is written; if a check fails, nothing is written. Certificates and reports never contain source values.

## Classification

Every certificate records what the copy is:

| `classification` | Meaning |
| --- | --- |
| `pseudonymised` | Keyed rules were used. Personal data. |
| `masked_without_key` | Only `null` and `const` were used. Unmasked columns may still identify people; treat as personal data unless shown otherwise. |
| `not_masked` | Nothing was masked. As personal as the source. |

Stunt never labels a copy anonymous: no tool can prove that data cannot be linked to a person using information it cannot see.

## Your checklist

| Obligation | What to do | How Stunt helps |
| --- | --- | --- |
| Data minimisation (GDPR Art. 5(1)(c), KVKK Art. 4) | Copy the smallest slice the tests need. | Roots with `where`/`limit`, `follow.children`, `follow.skip`. |
| Lawful basis (GDPR Art. 6, KVKK Art. 5) | Decide and record yours. | Not assessed by Stunt. |
| Special categories (GDPR Art. 9, KVKK Art. 6): health, religion, biometrics, criminal records… | Leave those columns out or mask them with `null`. | `null` rule; `unmasked_pii` flags columns by name and value but cannot recognise every special category, so list them yourself. |
| Storage limitation and erasure (GDPR Art. 5(1)(e), 17; KVKK Art. 7) | Include test copies in your retention policy and erasure requests; delete them when done. | `--report` and `--certificate` record which copy was made when and with which key id. |
| International transfers (GDPR Chapter V, KVKK Art. 9) | If the target sits in another country (cloud region included), meet the transfer rules. | Stunt writes only where you point it. |
| Security (GDPR Art. 32, KVKK Art. 12) | Restrict access to source, target, key, scripts and reports. | See below. |

## Security

- **Key:** at least 16 bytes, kept in a secret store. Never written to reports, certificates or error messages; reports carry only its irreversible `key_id`.
- **Connection URLs:** passwords are removed from the URLs in reports. Prefer `STUNT_SOURCE` and `STUNT_TARGET` over command-line arguments, which other users of the machine may see.
- **Scripts:** `--script` writes masked and unmasked columns as plain SQL. The file is personal data; restrict and delete it.
- **Error messages:** Stunt's own messages contain no values. Database servers' messages (a unique-key violation, say) may; check who can read your CI logs.
- **Targets:** test environments are often less protected than production. A masked copy is still personal data; protect the target accordingly.

## Towards anonymity

1. After the copy, **destroy the key** and never reuse it. This also ends consistent refreshes.
2. List identifying columns as `[certificate] quasi_identifiers` and tighten `k` and `max_below_k`.
3. Mask free-text columns with `null`: the leak scan catches addresses and numbers inside text, not names.
4. Assess the result against your supervisory authority's anonymisation guidance.

## Test data

All sample and test data in this repository is synthetic: reserved domains (`.test`, `example.com`, `example.org`), phone numbers in an unused `000` range, the card networks' published test card `4111 1111 1111 1111`, the IBAN registry's published examples, and `10000000146`, a widely published test value for the Turkish identity-number check digits. Do not add real personal data to this repository; such contributions are refused.
