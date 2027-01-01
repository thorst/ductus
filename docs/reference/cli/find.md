# `ductus find`

Everything the project says with some words in it: interfaces, destinations, assets, owners, applications and vendors by name; variables and secrets by name (never a value); settings and code by line, with the file and line. Every word must be there, ignoring case. A value written out where a secret belongs shows as `…` and is never searched; messages, tests and fixtures aren't either. Reads the project's files; exits 1 when nothing is found.

```text
ductus find [OPTIONS] <WORDS>...
```

**Arguments**

| | What it does | Default | Environment |
|---|---|---|---|
| `<WORDS>` | What to find: `lab01`, `mllp 6661`, `"Dr Smith"`. More than one word: all of them, in any order. |  |  |

**Options**

| | What it does | Default | Environment |
|---|---|---|---|
| `--in <GROUP>` | Only one group: interface, destination, asset, owner, application, vendor, variable, secret, setting or code. |  |  |
| `--json` | Print them as one JSON array. |  |  |
| `--limit <N>` | Print only the first N of each group, then how many more; 0 prints all. | `0` |  |
| `--root <ROOT>` | The project folder: the one with `interfaces/` and ductus.yaml. | `.` | `DUCTUS_PROJECT` |
| `--env <ENV>` | The environment whose variables and secrets are searched: environments/<env>.yaml and secrets/<env>.json. | `dev` | `DUCTUS_ENV` |

