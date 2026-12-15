# `ductus export`

Write this engine's database, without its messages, to one file for a new database (`ductus import`): people, tokens, pauses, file pickup's progress, dedupe keys, alerts, the deploy history and the audit log. Sealed with DUCTUS_SECRET_KEY. Refuses while messages wait or sit quarantined (`ductus drain --wait --stop` first). Straight from the database.

```text
ductus export [OPTIONS] --out <OUT>
```

**Options**

| | What it does | Default | Environment |
|---|---|---|---|
| `-o, --out <OUT>` | The file to write (refused if it exists): `--out adt-prod.dex`. |  |  |
| `--leave-messages` | Export even though messages wait, are held or sit quarantined: they stay in this database, unsent. |  |  |
| `--unsealed` | Write the file in the clear, without DUCTUS_SECRET_KEY. It holds password hashes and message keys (patient ids): keep it like a password file. |  |  |
| `--database-url <DATABASE_URL>` | The engine's database, as a PostgreSQL URL: `postgres://ductus@db1/ductus?sslmode=verify-full`. |  | `DUCTUS_DATABASE_URL` |

