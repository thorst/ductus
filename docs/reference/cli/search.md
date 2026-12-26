# `ductus search`

Find messages in the hot store and the archive (1.3.4), newest first: when, which interface, status, where it is (`hot`, `archived`, or both) and whether its payload is still kept. By key (the MRN, for HL7: `ordering.key`) or control id (MSH-10), an index lookup over any dates; by `--text`, `--type`, or interface, status and dates alone, a scan of at most 31 days, printed as the engine reads (about a second a page). Through the running engine's REST API; a key, control id or text needs a token with the `payloads` permission (a key is usually an MRN). Each search is in the audit log.

```text
ductus search [OPTIONS] [KEY]
```

**Arguments**

| | What it does | Default | Environment |
|---|---|---|---|
| `<KEY>` | The ordering key's value, exactly (`1000034`). |  |  |

**Options**

| | What it does | Default | Environment |
|---|---|---|---|
| `--control-id <CONTROL_ID>` | MSH-10, exactly, instead of (or as well as) the key. |  |  |
| `--text <TEXT>` | Text the message contains, as received (case matters): reads every message in the dates, at most 31 days (by default the last 31). |  |  |
| `--type <TYPE>` | MSH-9's code and event (`ADT^A08`); `*` matches any run of characters (`ADT^*`). |  |  |
| `--interface <INTERFACE>` | Only this interface's. |  |  |
| `--status <STATUS>` | Only this status: pending, sent, quarantined, filtered or duplicate. |  |  |
| `--from <FROM>` | Received on or after: a date (`2026-11-01`, midnight UTC) or a time (RFC 3339). |  |  |
| `--to <TO>` | Received before: a date or a time, as `--from`. |  |  |
| `--limit <LIMIT>` | At most this many (default 50, at most 500). |  |  |
| `--json` | The answer as the API gives it (JSON). |  |  |
| `--api <API>` | The engine's REST API. | `http://127.0.0.1:7700` | `DUCTUS_API_URL` |
| `--token <TOKEN>` | An operator token (`ductus token create <name> --role operator`). |  | `DUCTUS_API_TOKEN` |

