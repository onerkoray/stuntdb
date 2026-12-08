#!/usr/bin/env bash
# Re-measure the README's "Large databases" table.
#
#   createdb bench && psql -d bench -f bench/generate.sql
#   STUNT_SOURCE=postgres://user:pass@host/bench \
#   STUNT_TARGET_PG=postgres://user:pass@host/bench_copy \  # optional, empty database
#   bench/run.sh [path/to/stunt]
#
# Each run is repeated three times (the first PostgreSQL copy once); the
# README reports the best. Run it twice: the first pass warms the cache. The key
# below is a fixed benchmark key: the data is synthetic.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
stunt="${1:-stunt}"
: "${STUNT_SOURCE:?set STUNT_SOURCE to the benchmark database}"
export STUNT_SOURCE STUNT_KEY="benchmark key, synthetic data"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

measure() {  # times, name, then stunt arguments
  local times=$1 name=$2; shift 2
  for _ in $(seq "$times"); do
    rm -f "$work/copy.db"
    if command -v /usr/bin/time >/dev/null && /usr/bin/time -f '' true 2>/dev/null; then
      /usr/bin/time -f "$name: %e s, %M KB" "$stunt" run --report "$work/report.json" "$@" >/dev/null 2>"$work/err" \
        || { cat "$work/err" >&2; exit 1; }
      tail -1 "$work/err"
    else
      local TIMEFORMAT="$name: %R s (install GNU time for peak memory)"
      time { "$stunt" run --report "$work/report.json" "$@" >/dev/null 2>"$work/err" \
        || { cat "$work/err" >&2; exit 1; }; }
    fi
  done
}

measure 3 "orders limit 1000, to SQLite" -c "$here/orders-limit.toml" --target "sqlite:$work/copy.db" --create-schema
measure 3 "10k customers, dry run" -c "$here/customers.toml" --target "sqlite:$work/copy.db" --dry-run
measure 3 "10k customers, to SQLite" -c "$here/customers.toml" --target "sqlite:$work/copy.db" --create-schema
if [[ -n "${STUNT_TARGET_PG:-}" ]]; then
  # Once: the copy must start from an empty database.
  measure 1 "10k customers, to PostgreSQL" -c "$here/customers.toml" --target "$STUNT_TARGET_PG" --create-schema
  measure 3 "refresh, nothing changed" -c "$here/customers.toml" --target "$STUNT_TARGET_PG" --refresh
fi
