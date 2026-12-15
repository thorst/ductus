# `ductus import`

Write a `ductus export` file into a new, empty database, before any engine starts on it: its tables as the export's version had them, the rows, then this version's later migrations. Needs the old engine's DUCTUS_SECRET_KEY.

```text
ductus import [OPTIONS] <FILE>
```

**Arguments**

| | What it does | Default | Environment |
|---|---|---|---|
| `<FILE>` | The file `ductus export` wrote. |  |  |

**Options**

| | What it does | Default | Environment |
|---|---|---|---|
| `--check` | Read and check the whole file (whole, opens with this key, what it holds), writing nothing: no database needed. |  |  |
| `--database-url <DATABASE_URL>` | The new database, as a PostgreSQL URL: `postgres://ductus@db2/ductus?sslmode=verify-full`. |  | `DUCTUS_DATABASE_URL` |

