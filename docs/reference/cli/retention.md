# `ductus retention`

How long each interface keeps its messages (`retention:` in interface.yaml), changes in progress, shorter values waiting for a confirmation, each archiving interface's archive (`archive:`: how much, how small, how far behind, its windows and any waiting for a confirmation), expired partitions that had to stay, and what goes in the next 7 days (1.3.5: partitions that drop, and what each archive purges). Through the running engine's REST API.

```text
ductus retention [OPTIONS] [COMMAND]
```

**Options**

| | What it does | Default | Environment |
|---|---|---|---|
| `--api <API>` | The engine's REST API. | `http://127.0.0.1:7700` | `DUCTUS_API_URL` |
| `--token <TOKEN>` | An operator token (`ductus token create <name> --role operator`). |  | `DUCTUS_API_TOKEN` |

## `ductus retention confirm`

Apply an interface's shorter retention, and its archive's shorter windows (1.3.3): they delete the messages past them (operator token).

```text
ductus retention confirm [OPTIONS] <INTERFACE>
```

**Arguments**

| | What it does | Default | Environment |
|---|---|---|---|
| `<INTERFACE>` | The interface whose shorter retention or archive windows to apply. |  |  |

