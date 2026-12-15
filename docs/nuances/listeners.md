# Nuances: listeners' limits

What could surprise you here, why it is so, and what to do. Each entry has a level, 1 (day one) to 5 (expert): the [index](index.md) lists them all by level.

## A message over `max_message_mb` is refused, not cut (level 2)
- **What:** an MLLP or HTTP source takes messages of up to [`max_message_mb`](../reference/config/interface.md#sourcemllpmax_message_mb) (16 MB unless it says otherwise). An MLLP sender whose message grows past it has its connection closed with no ACK, and the engine's log says `a message over the listener's limit` with the sender's address and the limit; the sender keeps the message and sends it again, so the feed waits until the limit is raised or the message made smaller. An HTTP caller gets `413` with `{"error": "the request body is over this endpoint's limit of 16 MB"}`, logged once a minute per interface. Nothing over the limit is stored, and nothing is cut short. Until 0.9.3 an MLLP source had no limit and an HTTP source a fixed 2 MB that no page mentioned.
- **Why:** a listener holds a message in memory until it has all of it. Without a limit, one sender, or anyone who could reach the port, could send a message that never ends and fill the engine's memory (security finding F1). Refusing is safer than taking part of a message: a truncated HL7 message stored as whole is a wrong record.
- **What to do:** for a feed that carries documents (a PDF in an OBX segment, a FHIR bundle with attachments), set the limit above its largest message: `source: { mllp: { port: 6661, max_message_mb: 48 } }`. At most 63, so a [Ductus link](../configure/link.md) can carry anything an interface takes. A feed stuck with the log line above: raise the limit and deploy (a deploy in place applies it to the sender's next connection, which the refusal itself causes).

## A listener holds at most 1,000 connections (level 3)
- **What:** each listening port (an MLLP source's, an HTTP port, the REST API's, the link's) takes up to [`listeners.max_connections`](../reference/config/ductus.md#listeners) connections at once, 1,000 by default. Past it, a new connection is closed before anything is read, and the log says `refusing connections: the listener holds its listeners.max_connections already` once a minute per port, with how many were refused. A connection closed makes room for the next.
- **Why:** each open connection holds a file descriptor and some memory. Without a limit, anyone who can reach a port could open connections until the engine had no descriptor left, and then it couldn't open a file or a database connection either: every interface would stop, not only the one whose port was flooded.
- **What to do:** nothing for feeds: a sender keeps one connection or a few. A busy HTTP API called by many clients that keep connections open may need more: `listeners: { max_connections: 5000 }` in ductus.yaml. Keep the ports' total under the engine's file limit (the Linux service's `LimitNOFILE`, 65,536). If the log shows the limit reached on an MLLP port, look for a sender that opens a connection per message and never closes them (its vendor can fix it), or a flood (`allow:` and the firewall).

## An HTTP caller has 30 seconds to send a request's head, and an idle connection closes after 30 (level 3)
- **What:** on HTTP sources and the REST API, a request's method, path and headers must arrive within 30 seconds of the connection being ready for them, or the connection is closed. A kept-alive connection with no next request closes after the same 30 seconds; clients open a new one when they need it. MLLP connections have no such limit: senders keep them open for weeks, and that's normal.
- **Why:** a caller that sends a request a byte at a time (slowloris) once held its connection for good, since the HTTP server ran with no timer (0.9.3 fixed it); enough of them held every connection the port allows. Most web servers close idle connections sooner.
- **What to do:** nothing; HTTP clients reconnect by themselves. A caller on a very slow link with very large headers would have to be one that takes 30 s for a few kilobytes.

## A limit is per engine, and starts full again after a restart (level 3)
- **What:** `source.http.limit` counts each caller's requests in the engine's memory: two engines behind a load balancer each allow `per_minute`, and a restart or handover forgets the counts, so a caller can send a full burst again at once.
- **Why:** counting in the database would add a write to every request, for a limit whose job is to stop runaway loops, not to bill to the request.
- **What to do:** set it for one engine's share (half the promised rate with two engines behind a balancer). For a quota you're contractually held to, enforce it at the API gateway in front.

## The identity provider's keys are read when a request needs them (level 3)
- **What:** with `auth.jwt`, the JWK Set at `jwks` is read by the first request with a bearer token, then again when it's an hour old, or when a token names a key it doesn't list (at most once a minute). If it can't be read and none was read before, such requests get `503` with `Retry-After: 30`; if an older set is held, it keeps checking tokens with it. Nothing reads it between requests.
- **Why:** reading on demand means no background work for an interface nobody calls; reading again for an unknown key follows a provider's key rotation within a minute.
- **What to do:** let the engine reach the provider's JWKS URL (a proxy or firewall rule). After a key rotation, tokens signed with the new key work at their first request.

## A stored message doesn't record which caller sent it (level 2)
- **What:** with `auth`, respond-mode code gets the caller (`req.caller`), and `ductus_http_calls_total` counts each caller's requests, but a queue-mode message is stored without its caller's name.
- **Why:** the caller would be a new column on the message store's busiest table; that waits for its own measured step.
- **What to do:** give each partner its own interface (path) when you need to know who sent a message later, or have the sender put its identity in the message (an HL7 MSH-4, a JSON field), which the schema can require.
