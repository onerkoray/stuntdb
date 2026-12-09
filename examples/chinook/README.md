# Chinook: a worked example

[Chinook](https://github.com/lerocha/chinook-database) is a public sample
database of a music store (MIT): customers, employees, invoices, and a
catalogue of tracks, albums and artists. [`stunt.toml`](stunt.toml) takes the
customers in Brazil, Canada and the USA with their invoices and invoice
lines, brings along every track, album, artist, genre, media type and
support employee those rows point to, and masks every column that names,
locates or reaches a person.

```console
$ curl -LO https://raw.githubusercontent.com/lerocha/chinook-database/7f67772503d71ba90f19283c38e93923addb43fa/ChinookDatabase/DataSources/Chinook_Sqlite.sqlite
$ sha256sum Chinook_Sqlite.sqlite   # 7651ba378ac2fcd0dfc3c66fb101f7a7eed3ba39a612ec642b96e20702061f15
$ export STUNT_KEY=...              # any secret of 16+ characters
$ stunt run -c examples/chinook/stunt.toml --create-schema --certificate certificate.json
```

The slice keeps 2,600 of Chinook's 15,607 rows (26 of 59 customers, 182 of
412 invoices, 988 of 2,240 invoice lines, 949 of 3,503 tracks) and passes
all eight certificate checks. CI runs this example on every change.

## What the certificate caught on the way

The configuration is the third version; the first two failed, and the
failures are the point of the certificate.

1. **Customers in Brazil only, city and state kept.** k-anonymity failed:
   Chinook has one customer per city, so 60% of the slice could be singled
   out by city and state. The copy now keeps only the country (`City` and
   `State` become NULL, in `Invoice` as well), and every country in the
   slice has at least five customers. Argentina and Chile, with one customer
   each, are left out for the same reason.
2. **Five countries, names masked.** The leak scan failed on four columns:
   the album *Frank*, the track *New York* and the composer *Harris* hold
   values that are also customer names or places, and `Employee.City` held
   *Edmonton*, a customer's city that had been masked elsewhere. The
   employee's city and state are personal, so they are masked now. The
   catalogue is public, so `Album.Title`, `Artist.Name`, `Track.Name` and
   `Track.Composer` are listed under `[certificate] public`: the leak scan
   skips them, and the certificate names them in its summary so the
   exemption stays visible.

`Customer.Address` and `Invoice.BillingAddress` use the same rule
(`hash:12`), so an address masks the same way in both tables and the
`consistency` check can prove it.
