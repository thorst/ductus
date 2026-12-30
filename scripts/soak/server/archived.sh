#!/usr/bin/env bash
# What the engine's archive holds of the soak's archived feeds (`soak project --archive`), for
# `soak report --archived`: a line per sender's lane, whose messages are numbered from 0 (MSH-10 is
# `L<lane>-<number>`). Take it once the run has ended and `ductus retention` says the archive is
# through to then (a quiet feed's last segment waits up to an hour to fill).
#   bash archived.sh >archived.csv
#   DUCTUS_DATABASE_URL
set -euo pipefail
psql -X --csv -v ON_ERROR_STOP=1 "$DUCTUS_DATABASE_URL" -c "
  SELECT split_part(substr(control_id, 2), '-', 1)::int AS lane, count(*) AS rows,
         count(DISTINCT split_part(control_id, '-', 2)::bigint) AS different,
         max(split_part(control_id, '-', 2)::bigint) + 1 AS next
  FROM archive_index WHERE control_id LIKE 'L%-%' GROUP BY 1 ORDER BY 1"
