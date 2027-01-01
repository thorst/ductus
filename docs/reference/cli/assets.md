# `ductus assets`

The things interfaces share, and what uses each: databases, APIs, SFTP servers, directories, certificates and keys (resources.yaml), and shared code. With a name: that one in full, with every interface that uses it, how, who to ask, and the interfaces those feed. Reads the project's files (exits 1 when an interface's config doesn't load, or nothing has the name).

```text
ductus assets [OPTIONS] [NAME]
```

**Arguments**

| | What it does | Default | Environment |
|---|---|---|---|
| `<NAME>` | One asset by its name: an entry of resources.yaml (`patient_db`), or a shared file's path (`lib/codes.ts`). |  |  |

**Options**

| | What it does | Default | Environment |
|---|---|---|---|
| `--kind <KIND>` | Only one kind: database, api, sftp, ldap, certificate, pgp or code. |  |  |
| `--unused` | Only those nothing in the project uses. |  |  |
| `--json` | Print them as one JSON array, each with its uses. |  |  |
| `--limit <N>` | Print only the first N assets (with a name: its first N interfaces), then how many more; 0 prints all. | `0` |  |
| `--root <ROOT>` | The project folder: the one with `interfaces/` and ductus.yaml. | `.` | `DUCTUS_PROJECT` |
| `--env <ENV>` | The environment: `${NAME}` values come from environments/<env>.yaml, `${secret:NAME}` from secrets/<env>.json. | `dev` | `DUCTUS_ENV` |

