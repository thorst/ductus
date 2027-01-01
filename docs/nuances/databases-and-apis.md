# Nuances: databases and APIs

What could surprise you here, why it is so, and what to do. Each entry has a level, 1 (day one) to 5 (expert): the [index](index.md) lists them all by level.

## SQL Server: one result set, one batch per call (level 3)
- **What:** only the first result set is returned. Each `query`/`execute` is its own batch, so a transaction must begin and end within one call. Text parameters are sent as `nvarchar`: comparing them with a `varchar` column can skip its index (cast the parameter).

## `fetch()` and `api()` retry 5xx, 408 and 429 by default (level 3)
- **What:** those statuses become temporary errors (the message waits and retries). Pass `retry: false` to handle them yourself. Bodies are text only, up to 16 MB.

## `api()` headers: the API's, then yours (level 2)
- **What:** an API in `resources.yaml` brings its URL, headers and timeout. A header your code (or an HTTP destination) sets with the same name replaces the API's. Paths go under the API's URL (`/patients/1` under `https://h/api/v2` is `https://h/api/v2/patients/1`); a full URL is refused.
- **Why:** the token lives in one place, per environment, and never passes through interface code; overriding is for the rare call that needs something else.
- **What to do:** keep credentials in the API's `headers` (with `${secret:...}`), not in code. Tests answer with `mock.api("name", ...)`; `mock.fetch` doesn't answer `api()` calls.

## Write resource names out: `db("patient_db")`, not `db(name)` (level 2)
- **What:** `ductus validate` checks that every database and API named in code exists in `resources.yaml`, and `ductus impact` uses the same names to know which interfaces use what. A name computed at run time can't be seen before the code runs: validate warns (DX4), and impact doesn't know that code uses it. The engine itself doesn't check names at startup: a wrong name quarantines messages at run time.
- **What to do:** write the name in the call. If a shared helper takes a name, have callers pass a literal through a small wrapper per resource, or accept the warning knowingly. Run `ductus validate` before deploying (in CI).

## `fetch()` reaches only what `fetch.allow` lists, and never a link-local address (level 3)
- **What:** with [`fetch.allow`](../reference/config/ductus.md#fetchallow) in ductus.yaml, `fetch()` may send only to the hosts it lists: a name as the URL writes it (`lab.example.org`), every name under a domain (`*.hie.org`), or addresses and subnets (a URL with an address, or a name that resolves into one). Anything else fails with `` `evil.example` isn't on `fetch.allow` in ductus.yaml ``, and the message is quarantined with it; a redirect to anything else fails the same way. With or without a list, link-local addresses (`169.254.0.0/16`, `fe80::/10`, a cloud's metadata service) are refused, whether the URL names one or a name resolves to one. `api("name")` isn't held to the list: it goes to its resources.yaml URL.
- **Why:** code can send a message anywhere `fetch()` reaches. The list makes "anywhere" a short list a release's reviewer reads in one file, and it stops code that builds a URL from a message's content (`fetch(msg.get("OBX-5"))`) from being steered by a sender. In a cloud, `169.254.169.254` answers with the server's own credentials to whoever asks from it, which no interface ever needs.
- **What to do:** list every host your interfaces call with `fetch()`, and use `api()` for anything with a token. Behind an HTTP proxy (`HTTPS_PROXY`), the proxy looks names up: a name is then checked as written, not by its addresses.

## A redirect is followed only where it can't leak (level 3)
- **What:** an `api()` call follows a redirect only on its API's own origin (scheme, host and port); a redirect anywhere else isn't followed, and the code gets the `3xx` answer (`r.status`, `r.headers.location`) to decide. A `fetch()` follows redirects (up to 10) except from `https` to plain `http`, which it answers the same way. Each hop is checked against `fetch.allow`.
- **Why:** an API's headers carry its token. On a redirect to another host the HTTP client drops `Authorization` and cookies, but not a header of the API's own (`x-api-key`), so following one sent the token wherever the redirect said (security finding F13, 0.9.3). A downgrade to `http` would send the request in the clear.
- **What to do:** nothing for APIs that don't redirect elsewhere. One that hands out download links on another host (a file store's signed URL): read `r.headers.location` and `fetch()` it, so it goes without the API's headers.

## Dedicated connection pools only for dedicated interfaces (level 4)
- **What:** `dedicated_pools` needs `isolation: dedicated`; shared-pool interfaces use the shared pools from `resources.yaml`.

## An OAuth2 token is fetched once per API per engine, and again after a 401 (level 2)
- **What:** an `apis:` entry with `oauth2:` has one token in each engine, shared by every interface's `api()` calls and `http` destinations that use it. It's fetched when first needed, again a minute before its `expires_in` ends (halfway, for one shorter than two minutes; after 5 minutes when the server doesn't say), and again when the API answers 401 to it: that request is then sent once more with the new token. A code-set `Authorization` header wins, and no token is fetched for that call.
- **Why:** token servers limit how often a client may ask, and a token can be revoked or forgotten before its time (a server restart); one more try with a new token covers that without failing the message.
- **What to do:** nothing usually. Two engines get two tokens: if the server allows one active token per client, give each engine its own client. A 401 even to a new token means the client may not do this (its scope, its rights at the server): an `http` destination's message then waits like a network failure (see below); in code, `r.status` is 401.

## When the token server refuses, messages wait: they aren't quarantined (level 2)
- **What:** a token request that fails (the server down, `invalid_client`, a wrong key) fails the call as a temporary error: an `http` destination's message is retried with its back-off, and `api()` in code throws an error that makes the message wait. The error names the API and the server's answer: "api `epic`: couldn't get a token from https://…/token: 401 invalid_client (…)". After a failure, calls in the next 5 seconds get the same error without asking the server again.
- **Why:** no message is to blame for a bad secret or a server outage; quarantining every message while it lasts would leave a pile to resend. Waiting 5 s keeps a broken setup from sending the token server one request per message.
- **What to do:** watch the destination's "failing" alert, and `ductus doctor` (it fetches a token and quotes the answer). Fix the secret or key for that environment, then `ductus reload`; the messages that waited go on their own.

## A kept answer is the engine's own, and only in memory (level 3)
- **What:** a lookup with `{ cache: "1h" }` is answered from one cache for the whole engine, so an interface can get an answer another one asked for, up to its *own* `cache` time old. Each engine of a cluster has its own, and so has an interface with `isolation: process`: two engines can give different answers until the older one's time is up. A start, a handover or an upgrade begins with an empty one. Emptying it by hand reaches that engine only, not an `isolation: process` interface's. An answer over 1 MB is never kept, and a resend may use a kept answer. `ductus bench` with mocks calls the mock every time.
- **Why:** the answers may be patient data, so they're never written to disk or sent to another engine; asking again after a restart costs one query per answer.
- **What to do:** choose a time such that two messages a minute apart may see different answers. If a correction must show at once on every engine, empty each one, or leave `cache` out. When a database's "From the cache" stays low against its calls although values repeat, look whether the SQL or its parameters differ each time (a timestamp, the message's id), then raise [`lookups.cache_mb`](../reference/config/ductus.md#lookupscache_mb).
