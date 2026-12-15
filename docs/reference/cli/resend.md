# `ductus resend`

Send a period's messages again to one destination: what it quarantined (the default), what it didn't get (--missing: also filtered, and messages from before the destination was added, the backfill), or everything (--all: a receiver lost what it got). Prints what would go first; --dry-run stops there. Each message keeps its id and goes ahead of what waits in its lane; at most 100,000 messages per resend. Through the running engine's REST API (operator; --key also needs `payloads`).

```text
ductus resend [OPTIONS] --since <SINCE> <INTERFACE> [DESTINATION]
```

**Arguments**

| | What it does | Default | Environment |
|---|---|---|---|
| `<INTERFACE>` | The interface whose messages to send again. |  |  |
| `<DESTINATION>` | Which destination (needed when the interface has several). |  |  |

**Options**

| | What it does | Default | Environment |
|---|---|---|---|
| `--since <SINCE>` | From: a duration back from --until (`24h`, `7d`) or a time (`2026-12-14T02:00:00Z`). |  |  |
| `--until <UNTIL>` | Until this time (exclusive). Default: now. |  |  |
| `--quarantined` | What the destination quarantined (the default). |  |  |
| `--missing` | Everything the destination didn't get: quarantined, filtered, or no delivery at all. |  |  |
| `--all` | Everything, sent too. |  |  |
| `--key <KEY>` | Only this ordering key's messages (its value as the engine stores it, such as the MRN). |  |  |
| `--dry-run` | Print what would go and change nothing. |  |  |
| `--reason <REASON>` | Why (kept with each message's actions and in the audit log). |  |  |
| `--api <API>` | The engine's REST API. | `http://127.0.0.1:7700` | `DUCTUS_API_URL` |
| `--token <TOKEN>` | An operator token (`ductus token create <name> --role operator`). |  | `DUCTUS_API_TOKEN` |

