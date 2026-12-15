# Security

Ductus is a healthcare integration engine before its 1.0 release: **don't put real patient data
through it yet.** Its own security audit is done (v0.9: no critical or high finding open); a paid
outside review follows once there is income for one. What Ductus protects, from whom, and what it leaves to the server, the
database and you: [the threat model](docs/operate/security.md), with where the audit stands.

## Reporting a vulnerability

Please report it privately, never in a public issue, pull request or discussion:

- GitHub: **Security > Report a vulnerability** on this repository (private vulnerability
  reporting), or
- email **admin@getductus.com**.

Include what you found, how to reproduce it, and the version (`ductus --version`) or commit.
Please don't test against an engine that carries real patient data, and don't read more data than
you need to show the problem.

This is a one-person project, so replies are best effort, but every report is read and taken
seriously. The reply says whether it's a vulnerability, how serious (the severity scale in
[the threat model](docs/operate/security.md#the-audit)) and what happens next. A fix is released,
and a GitHub security advisory published, before the details are public; you're credited in the
advisory if you'd like to be.

## What counts

Anything that lets someone:

- read or change messages, or the audit log, without the role or permission it needs (reading a
  payload needs `payloads`);
- run code outside the interface sandbox (interface code reaches the outside only through `db()`,
  `api()`, `fetch()`, `env()` and `secret()`, and loads modules only from its project);
- get past the API's sign-in, tokens, sessions or roles;
- learn a secret or a private key from the engine, its API, its logs or its error texts;
- crash the engine, or exhaust its memory, from the network without an account.

Not a vulnerability here: what [the threat model](docs/operate/security.md#who-its-protected-from)
leaves to the site (someone with root or the engine's account on the server, or the database's
login, can read everything), and the known gaps it lists (for example, sign-ins slowed per
username but not per address).
Reports about those are still welcome as issues.

## What's checked automatically

Every push and every day, CI checks the dependencies against the public vulnerability databases
(RustSec, GitHub's), the licenses, the container image, and the code (CodeQL); fuzzers run every
parser a sender reaches; secret scanning refuses a committed credential. The list, and what each
catches: [the automatic checks](docs/operate/security.md#the-automatic-checks). Reports of what
those miss are the most valuable ones.

## Supported versions

| Version | Security fixes |
|---|---|
| The newest minor (from 1.0) | Yes, as a patch release: fixes only, no database change |
| The minor before it | Yes, for 90 days after the newest minor's first release (the release notes give the date): time to plan the upgrade |
| Older minors | No: upgrade, within a major from any version to any later one |
| Before 1.0 | No: a fix goes into the **next release**, not into older ones |

Each advisory says which releases were affected. When a fix in a library can't wait for a release,
[build your version with it](docs/operate/vulnerabilities.md#patch-it-yourself).
