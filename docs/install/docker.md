# Docker

The image runs the same engine as the packages, in a container: Debian 13 slim, the binary at
`/usr/local/bin/ductus`, the system's CA certificates, running as user `ductus` (uid 10001),
never root. The project is mounted read-only at `/project`.

**Use it** to try Ductus with its database in one command, to develop with containers, and in
production where everything else already runs in them. **Don't** where senders can't wait a moment:
replacing a container closes its ports while the new one starts, and the Linux package's service
refuses none ([nuance](../nuances/upgrades.md#windows-and-containers-a-restart-is-a-short-gap-level-2)).
On Kubernetes, use the [Helm chart](kubernetes.md): a cluster there rolls a new image one pod at
a time with nothing lost.

## The image

From 1.0, every release is at `ghcr.io/thorst/ductus`, for x64 and 64-bit ARM under one name:

```sh
docker pull ghcr.io/thorst/ductus:1.0
```

| Tag | What you get | Use it |
|---|---|---|
| `1.0.0` | This release, always | In production: you decide when it changes |
| `1.0` | The newest patch of 1.0: fixes only, no database change | Where a pull may bring a fix by itself |
| `1` | The newest 1.x | To try things out |

There is no `latest`: a database can't go back across a major version, so an engine shouldn't cross
one because someone pulled an image. For a tag nobody can move, pin the digest
(`ghcr.io/thorst/ductus@sha256:…`, which `docker pull` prints). Who built it:
[the attestation](download.md#check-who-built-it-the-attestation).

**Your project inside it**, so a release of your interfaces is one image:

```dockerfile
FROM ghcr.io/thorst/ductus:1.0.0
COPY . /project
```

### Without a registry

The release page has the same image as a file for each kind of machine
([which one](download.md#which-file)). On a server without internet access:

```sh
docker load -i ductus-1.0.0-image-linux-x64.tar.gz     # it's then ghcr.io/thorst/ductus:1.0.0
```

## Try it with Compose

From a clone of the repository:

```sh
export IMAGE=ghcr.io/thorst/ductus:1.0
PROJECT=$PWD/examples/adt-relay docker compose -f packaging/docker/compose.yaml up
```

To try changes not yet released, build the image yourself (`docker build -t ductus:dev .`) and leave
`IMAGE` out: the Compose file's default is `ductus:dev`.

That starts Postgres 18 and the engine on the example project. Then, in a second terminal, make
yourself an account (the database is the container's, so the command runs there):

```sh
docker compose -f packaging/docker/compose.yaml exec engine ductus user create me --role admin
```

and sign in to the web UI at `http://127.0.0.1:7700`.

The Compose file is short and worth reading before you change it:

```yaml
# compose.yaml (packaging/docker/compose.yaml, in part)
services:
  engine:
    image: ${IMAGE:-ductus:dev}
    environment:
      DUCTUS_DATABASE_URL: postgres://ductus:${POSTGRES_PASSWORD:-ductus}@postgres/ductus
      DUCTUS_ENV: ${DUCTUS_ENV:-dev}
      DUCTUS_SECRET_KEY: ${DUCTUS_SECRET_KEY:-}
    volumes:
      - ${PROJECT:?set PROJECT to your project folder}:/project:ro
    ports:
      - 127.0.0.1:7700:7700   # the API and web UI: this machine only
      - 6661:6661             # each interface's listener
    stop_grace_period: 45s
```

## What to know

- **Settings are environment variables**, the same as everywhere
  ([the list](index.md#what-every-install-has-in-common)). Keep `DUCTUS_SECRET_KEY` and the
  database password out of the Compose file: Compose reads `${...}` from a `.env` file beside it
  (one you don't commit), and an orchestrator can pass its secrets in as environment variables.
  The engine reads them only as variables, not as files.
- **The API listens on `0.0.0.0:7700` inside the container**, so Docker can publish it: the
  image sets `DUCTUS_API_LISTEN=0.0.0.0:7700`, which wins over `api.listen` in ductus.yaml
  (set the variable to move it). Publish
  it to `127.0.0.1` (as above) unless the API has [`tls:`](../configure/tls.md#the-web-ui-and-the-api)
  or a TLS proxy is in front: the web UI's sign-in needs HTTPS anywhere but on the machine itself.
- **Publish each interface's listener** (`6661:6661` for an MLLP port). `ductus ports` lists
  every port a project listens on.
- **Give a stop time.** Docker waits 10 s by default before it kills a container; a clean stop
  can need up to `DUCTUS_STOP_TIMEOUT` (30 s). `stop_grace_period: 45s` (or
  `docker stop --time 45`) lets the engine finish the messages in hand
  ([what finishes](../nuances/delivery.md#stopping-the-engine-what-finishes-and-what-waits-level-2)).
- **The project is read-only**: interfaces change through Git, never inside a running container.
  With the project mounted, `docker kill --signal HUP <container>` after a change reloads it:
  a new engine starts inside the container beside the running one and takes over, so senders
  are refused nothing and the container never restarts; one that can't start leaves the running
  engine as it was, and `docker logs` says why
  ([nuance](../nuances/upgrades.md#sighup-reloads-the-engine-it-no-longer-ends-it-level-2)). A file
  destination needs a volume of its own, writable by uid 10001.
- **Release mode needs no volume**: `-e DUCTUS_RELEASES=/tmp/ductus-releases` (and no project
  mounted) runs the release deployed to its environment, unpacked from the database at every
  start; `ductus deploy` applies a new one inside the container the same way
  ([releases](../operate/releases.md#deploy-a-release)). The image's working folder is `/project`,
  the project when none is set (no `DUCTUS_PROJECT`, which release mode refuses beside it).
- **The database** in the Compose file is for trying it out. For anything that matters, point
  `DUCTUS_DATABASE_URL` at the DBA's Postgres ([PostgreSQL](postgres.md)).
- **Time zone**: the image runs on UTC. Cron schedules, quiet hours and `monitor:` times are
  read on the container's clock unless ductus.yaml names the site's zone: set
  [`timezone: America/Chicago`](../configure/ductus-yaml.md#the-sites-time-zone) (your IANA
  zone). It needs no zone files in the image.
