# `ductus console`

Give one interface a `console` level of its own for a while, to look into something in production without a deploy: which of its code's `console` lines reach the engine's log. It ends by itself (--for), and when the engine restarts. At `debug` its errors are logged in full too, so the log can hold patient data: the token needs the `payloads` permission, and the audit log says who asked. Through the running engine's REST API.

```text
ductus console [OPTIONS] <INTERFACE> [LEVEL]
```

**Arguments**

| | What it does | Default | Environment |
|---|---|---|---|
| `<INTERFACE>` | The interface whose code's lines to log. |  |  |
| `<LEVEL>` | `debug` (every line, and errors in full), `info`, `warn` or `off`. |  |  |

**Options**

| | What it does | Default | Environment |
|---|---|---|---|
| `--for <DURATION>` | How long: `15m`, `2h`; at most a day. | `15m` |  |
| `--reason <REASON>` | Why (kept in the audit log). |  |  |
| `--end` | End it now: the environment's `console:` applies again. |  |  |
| `--api <API>` | The engine's REST API. | `http://127.0.0.1:7700` | `DUCTUS_API_URL` |
| `--token <TOKEN>` | An operator token (`ductus token create <name> --role operator`). |  | `DUCTUS_API_TOKEN` |

