# `ductus archive`

The archive (`archive:` on an interface): `ductus archive replay` queues archived messages again as new messages (the official build, 1.3.7). Searching it is `ductus search`; its sizes and windows, `ductus retention`.

```text
ductus archive [OPTIONS] <COMMAND>
```

## `ductus archive replay`

Queue archived messages again as new messages: an interface's, received in a period, maybe one key, control id, type or status; into that interface (or --to-interface) for its destinations (or --destination), through their code as deployed now. For messages past the hot window: a receiver lost them, a new destination needs the history. Each is a new message (new id, at the back of its lane, never deduplicated) whose page says where it came from. Prints what would go first; --dry-run stops there. Messages still in the hot store are skipped (`ductus resend` those). At most 100,000 a replay. The official build; in production its license needs `replay`. Through the running engine's REST API (operator, with `payloads`).

```text
ductus archive replay [OPTIONS] --from <FROM> --to <TO> <INTERFACE>
```

**Arguments**

| | What it does | Default | Environment |
|---|---|---|---|
| `<INTERFACE>` | The archived messages' interface. |  |  |

**Options**

| | What it does | Default | Environment |
|---|---|---|---|
| `--from <FROM>` | Received on or after: a date (`2026-03-01`, midnight UTC) or a time (RFC 3339). |  |  |
| `--to <TO>` | Received before: a date or a time, as `--from`. |  |  |
| `--key <KEY>` | Only this ordering key's messages (the MRN, for HL7 by default). |  |  |
| `--control-id <CONTROL_ID>` | Only this MSH-10. |  |  |
| `--type <TYPE>` | Only this MSH-9 type (`ADT^A08`; `*` matches any run of characters: `ADT^*`). |  |  |
| `--status <STATUS>` | Only messages archived with this status: sent, filtered or quarantined. |  |  |
| `--to-interface <TO_INTERFACE>` | Queue them into this interface instead (its code and destinations). |  |  |
| `--destination <DESTINATION>` | Only to this destination (repeat it for more). Default: all of the interface's. |  |  |
| `--skip-replayed` | Leave out messages a replay queued before (by default they go again, counted). |  |  |
| `--dry-run` | Print what would go and queue nothing. |  |  |
| `--reason <REASON>` | Why (kept in the audit log). Required to queue. |  |  |
| `--api <API>` | The engine's REST API. | `http://127.0.0.1:7700` | `DUCTUS_API_URL` |
| `--token <TOKEN>` | An operator token (`ductus token create <name> --role operator`). |  | `DUCTUS_API_TOKEN` |

