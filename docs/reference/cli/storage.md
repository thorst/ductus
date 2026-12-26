# `ductus storage`

What each interface stores (1.3.5): messages and bytes a day over the last 7 and 28 days, by message type; the hot store on disk now and the size it settles at at that rate; each archive's size now and in 30, 90 and 365 days. From counts the engine keeps as it stores (since the upgrade to 1.3.5) and the database's catalog: nothing is scanned. Through the running engine's REST API.

```text
ductus storage [OPTIONS]
```

**Options**

| | What it does | Default | Environment |
|---|---|---|---|
| `--json` | The report as JSON (`GET /api/v1/storage`), every field. |  |  |
| `--api <API>` | The engine's REST API. | `http://127.0.0.1:7700` | `DUCTUS_API_URL` |
| `--token <TOKEN>` | An operator token (`ductus token create <name> --role operator`). |  | `DUCTUS_API_TOKEN` |

