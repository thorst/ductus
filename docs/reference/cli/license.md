# `ductus license`

The license: which build this is and what its installed license file grants, or install one (`ductus license install FILE`). Straight from the engine's database, which keeps the file for every engine on it. The community edition takes none (it has no paid features); the official build runs as the community edition until one is installed, and a lapsed one only locks changes to paid features' settings: nothing stops messages.

```text
ductus license [OPTIONS] [COMMAND]
```

## `ductus license show`

Show the license (what `ductus license` alone does): the edition, whose license it is, what it grants, when it ends, and what to do when someone should act.

```text
ductus license show [OPTIONS]
```

**Options**

| | What it does | Default | Environment |
|---|---|---|---|
| `--json` | Print it as JSON (what `GET /api/v1/license` answers), for scripts and monitoring. |  |  |

## `ductus license install`

Install a license file (as received: its signature covers what it grants). In force at once for every engine on the database, recorded in the audit log (`license.install`). Refused, saying why, when this build doesn't accept it (the community edition takes none; a damaged, unsigned or ended file is refused).

```text
ductus license install [OPTIONS] <FILE>
```

**Arguments**

| | What it does | Default | Environment |
|---|---|---|---|
| `<FILE>` | The license file, e.g. `mercy-health.ductus-license`. |  |  |

