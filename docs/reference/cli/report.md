# `ductus report`

Put what the engine left about a problem in one file to read and send us: `ductus report hang` (1.2.10), after the service ended a hung engine or the log said its scheduler stalled.

```text
ductus report [OPTIONS] <COMMAND>
```

## `ductus report hang`

The hangs this server's engine had: when (the hangs folder's history), what it was doing (the stall detector's newest reports), the version and system, and the engine's last log lines (`journalctl -u ductus`; on Windows `service.log` and the engine's log). Written to a plain text file in this folder for you to read first: no message's content is in it (the engine's log never holds any), but it names interfaces, destinations and hosts. Dumps of hung processes (Windows) are listed, not included: send one only if we ask.

```text
ductus report hang [OPTIONS]
```

**Options**

| | What it does | Default | Environment |
|---|---|---|---|
| `--from <FROM>` | The hangs folder. Default: `DUCTUS_HANGS`, else `/var/lib/ductus/hangs` (Linux) or `%ProgramData%\Ductus\logs\hangs` (Windows), where the service keeps it. |  |  |
| `--out <OUT>` | The file to write. Default: `ductus-hang-report-<time>.txt` in this folder. |  |  |
| `--lines <LINES>` | Log lines to include, the newest (default 400). | `400` |  |

