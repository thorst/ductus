# `ductus api`

APIs both ways: a key for an `apis:` entry with `oauth2:` that signs its token requests (SMART Backend Services) and the public half to register with the server; and the OpenAPI document of the project's HTTP sources, for the partners who call them.

```text
ductus api [OPTIONS] <COMMAND>
```

## `ductus api key`

Print a new private key (P-384, PEM) for `oauth2.private_key`. Pipe it into a secret so it never sits in a file: `ductus api key | ductus secret set EPIC_JWT_KEY --env prod`.

```text
ductus api key [OPTIONS]
```

## `ductus api jwks`

Print the JWK Set of an API entry's `oauth2.private_key` (its public half, with `kid`), to register with the server (its "JWK Set" or "public key" field).

```text
ductus api jwks [OPTIONS] <API>
```

**Arguments**

| | What it does | Default | Environment |
|---|---|---|---|
| `<API>` | The `apis:` entry. |  |  |

**Options**

| | What it does | Default | Environment |
|---|---|---|---|
| `--root <ROOT>` | The project folder: the one with `interfaces/` and ductus.yaml. | `.` | `DUCTUS_PROJECT` |
| `--env <ENV>` | The environment: `${NAME}` values come from environments/<env>.yaml, `${secret:NAME}` from secrets/<env>.json. | `dev` | `DUCTUS_ENV` |

## `ductus api doc`

Print (or write) the OpenAPI 3.1 document of the project's HTTP sources: their paths, methods and parameters, each body's media type and `schema:`, how callers authenticate (`auth:`), and the answers the engine gives. Give it to the partners who call them.

```text
ductus api doc [OPTIONS]
```

**Options**

| | What it does | Default | Environment |
|---|---|---|---|
| `--port <PORT>` | Only the HTTP sources on this port. |  |  |
| `--out <FILE>` | Write it to this file instead of printing it. |  |  |
| `--root <ROOT>` | The project folder: the one with `interfaces/` and ductus.yaml. | `.` | `DUCTUS_PROJECT` |
| `--env <ENV>` | The environment: `${NAME}` values come from environments/<env>.yaml, `${secret:NAME}` from secrets/<env>.json. | `dev` | `DUCTUS_ENV` |

