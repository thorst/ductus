# `ductus pause`

Pause a destination at once: nothing is sent or retried until `ductus resume <interface> [destination]`; messages keep queueing. Act first, explain after: the reason is optional, and running it again with --reason adds one. With --link, pause a `source: link` interface's links instead: its sending engines hold their messages (planned maintenance here) until --until or `ductus resume <interface> --link`. Through the running engine's REST API.

```text
ductus pause [OPTIONS] <INTERFACE> [DESTINATION]
```

**Arguments**

| | What it does | Default | Environment |
|---|---|---|---|
| `<INTERFACE>` | The interface whose destination to pause (with --link: whose links). |  |  |
| `<DESTINATION>` | Which destination (needed when the interface has several). |  |  |

**Options**

| | What it does | Default | Environment |
|---|---|---|---|
| `--reason <REASON>` | Why (can be added later). With --link, the sending engines show it on their destination's page. |  |  |
| `--link` | Pause the interface's links (`source: link`): its sending engines hold their messages, say so on their destination's page and don't alert until --until (plus a minute). Messages already on their way are stored; its destinations and other interfaces go on. |  |  |
| `--until <UNTIL>` | With --link: when the pause ends by itself, as a duration from now (`2h`) or a time (`2026-12-03T02:30:00Z`). Without it, the pause lasts until `ductus resume <interface> --link`. |  |  |
| `--api <API>` | The engine's REST API. | `http://127.0.0.1:7700` | `DUCTUS_API_URL` |
| `--token <TOKEN>` | An operator token (`ductus token create <name> --role operator`). |  | `DUCTUS_API_TOKEN` |

