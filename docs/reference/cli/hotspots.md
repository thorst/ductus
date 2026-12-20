# `ductus hotspots`

Where each destination's backlog sits: the lanes messages wait in (the ordering key's hash), the first message of each (key, age, attempts, last error), and which worker a failing message holds up. With `--traffic`, where an interface's latest messages went instead: per lane, per worker, its busiest keys and, in a cluster, per member. Through the running engine's REST API (viewer token; keys need the `payloads` permission).

```text
ductus hotspots [OPTIONS] [INTERFACE]
```

**Arguments**

| | What it does | Default | Environment |
|---|---|---|---|
| `<INTERFACE>` | Only this interface (required with `--traffic`). |  |  |

**Options**

| | What it does | Default | Environment |
|---|---|---|---|
| `--lanes <LANES>` | Lanes to list, most first (default 10). |  |  |
| `--traffic` | Where the interface's latest messages went (1.2.7), not where they wait. |  |  |
| `--last <LAST>` | With `--traffic`: how many of the latest messages to count (default 1000, at most 10000). |  |  |
| `--api <API>` | The engine's REST API. | `http://127.0.0.1:7700` | `DUCTUS_API_URL` |
| `--token <TOKEN>` | An operator token (`ductus token create <name> --role operator`). |  | `DUCTUS_API_TOKEN` |

