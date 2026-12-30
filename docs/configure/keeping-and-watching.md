# Keeping and watching

How long an interface's messages are kept, what operations expects of it, and who hears when it
doesn't happen.

## How long: `retention` and `quarantined`

[`retention`](../reference/config/interface.md#retention) on an interface overrides the project's
(ductus.yaml, `7w` by default) for that interface: `1w`, `3w` or `7w`.

```yaml
# interfaces/adt-in/interface.yaml, in part
retention: 1w          # a busy feed nobody looks back on
quarantined: keep      # the default: until a person resolves them
```

The rules are the project's: whole partitions dropped, kept at least the window, nothing waiting
ever deleted, a shorter window waiting for `ductus retention confirm adt-in`
([how long messages are kept](ductus-yaml.md#how-long-messages-are-kept)). Change it per interface
when its feed is far busier or far more looked-back-on than the rest. One change at a time per
interface ([nuance](../nuances/retention.md#one-retention-change-at-a-time-per-interface-level-3)).

[`quarantined`](../reference/config/interface.md#quarantined) is the same choice as the project's,
for this interface's quarantined messages past the window: `keep` them in the held area until
someone resends, corrects or dismisses them, or `purge` them with the rest
([nuance](../nuances/retention.md#quarantined-messages-are-kept-until-resolved-unless-you-say-purge-level-2)).

## Longer: `archive`

[`archive: true`](../reference/config/interface.md#archive) (1.3.1) keeps this interface's messages
past its `retention`, compressed (4 to 7 times smaller for HL7, measured), in the same database:
written a few minutes after each message is finished, beside the hot store, never in a message's
path.

```yaml
# interfaces/quest-results/interface.yaml, in part
retention: 3w          # the hot store: the console, resends, the queue
archive: true          # and kept past it, compressed
```

Use it for the feeds someone has to look back on for years (results, orders, billing); skip it for
ADT the source systems keep anyway. `true` keeps everything for [`ductus.yaml`'s
windows](ductus-yaml.md#the-archives-windows), forever if it gives none, so size the disk for it first
([nuance](../nuances/retention.md#the-archive-keeps-what-its-windows-say-forever-by-default-level-1)).

**Windows** (1.3.3) say how long instead: the payloads (what was received) and the index rows (that
it came, found by MRN or control id), with rules by message type and status:

```yaml
# interfaces/quest-results/interface.yaml, in part
retention: 3w
archive:
  payloads: 1y
  index: 7y
  rules:
    - { type: "ORU^R01", status: sent, payloads: 7y }    # final results: all of it, seven years
    - { status: filtered, payloads: 0, index: 90d }      # filtered: that it came, for a quarter
```

`Nd`, `Nw`, `Nmo`, `Ny`, `forever`, or `0` for payloads (rounded up to whole days, a month as 31
and a year as 365.25: [nuance](../nuances/retention.md#window-lengths-round-up-a-month-is-31-days-a-year-36525-level-2));
the index window is at least the payload window, which `ductus validate` checks; the first rule a
message matches decides, and rules given here replace `ductus.yaml`'s. Windows that would delete
sooner than the ones applied wait for `ductus retention confirm`
([nuance](../nuances/retention.md#shorter-archive-windows-need-a-confirmation-level-2)), and what
passed its windows is deleted once a day. Turned off, the archive keeps being purged by its last
windows ([nuance](../nuances/retention.md#turning-the-archive-off-keeps-its-windows-level-3)).

A partition past its retention waits until the archive has its messages
([nuance](../nuances/retention.md#expired-partitions-wait-for-the-archive-level-2)). Turned on for an
interface with history, it archives that too
([nuance](../nuances/retention.md#turning-the-archive-on-archives-the-history-too-level-2)), except
what's already past its windows
([nuance](../nuances/retention.md#a-message-already-past-its-window-isnt-archived-level-3)). How it
works and what to watch: [the archive](../operate/retention.md#the-archive) and [its
windows](../operate/retention.md#the-archives-windows).

**The cold tier** (1.3.6, the official build) moves segments older than `after` out of Postgres to
an object store named in [`ductus.yaml`'s `cold_stores`](ductus-yaml.md#the-cold-tiers-stores),
with the index left behind, so searches still find everything:

```yaml
# interfaces/quest-results/interface.yaml, in part
archive:
  payloads: 7y
  cold: { after: 90d, store: offsite }   # older segments to S3; the index stays in Postgres
```

Reading a moved message fetches its segment from the store, a few milliseconds on a LAN
([nuance](../nuances/retention.md#a-cold-segment-is-read-from-its-store-each-time-level-3)). How
it works: [the cold tier](../operate/retention.md#the-cold-tier).

**Locked archives (WORM)** (1.3.8, the official build): where a rule says records can't be changed or
deleted before a date, `lock` has the store itself hold each object until then:

```yaml
# interfaces/quest-results/interface.yaml, in part
archive:
  payloads: 7y
  cold: { after: 90d, store: offsite, lock: 7y }   # nobody can delete these for 7 years
```

A lock **can't be undone or shortened**, by you or by us, so try it with a bucket and a short length
of its own first. What the bucket needs, and what Ductus checks:
[locked archives](../operate/retention.md#locked-archives-worm).

None of these apply to an HTTP source in `respond` mode: it keeps nothing.

## What's expected: `monitor`

The engine can't know that a quiet feed is a problem: ADT from an EHR that stops for half an hour
in the afternoon is an outage, a lab's nightly file that doesn't come by 07:00 is one too, and a
test feed that's quiet all week is fine. So **nothing is expected until you say so**
([nuance](../nuances/monitoring.md#nothing-is-expected-until-you-say-so-level-2)), in the terms the receiving
team uses, with [`monitor`](../reference/config/interface.md#monitor):

```yaml
# interfaces/adt-in/interface.yaml, in part
monitor:
  active_within: 30m              # something received every 30 minutes...
  between: "06:00-22:00"          # ...during these hours (ductus.yaml's timezone)
  behind: { messages: 500, age: 10m }
```

```yaml
# interfaces/quest-results/interface.yaml, in part
monitor:
  active_by: "Mon-Fri 07:00"      # the nightly file, by 07:00 on weekdays
  from: "18:00"                   # counting what arrived since 18:00 the evening before
```

| Setting | Breaking it is | For |
|---|---|---|
| `active_within` (with `between`) | **silent** | Feeds that never stop in normal operation: set it a little above the longest normal gap. |
| `active_by` (with `from`) | **missed** | Feeds that come once a day or week: a nightly file, a Monday batch. |
| `behind` (messages, age, or both) | **behind** | Queues: when the receiving department would call it late. A count alone misses an overnight stall; an age alone misses a daytime pile-up that still moves; give both for busy feeds. |
| `empty_keys` (`last`, `percent`) | **keyless** | On by default: an `ordering.key` or `dedupe.keys` that reads empty in 90% of the last 100 messages is almost always a path that doesn't match the sender's messages. Lower `last` for a quiet feed, `percent` where some messages carry no key on purpose, `percent: 0` to turn it off. |
| `hotspot` (`last`, `percent`) | **hotspot** | On by default for interfaces with an `ordering.key` and at least 2 lanes: one lane carrying 50% of the last 1,000 messages (and at least twice an even share) means one key, or a few, send far more than the rest, and each lane goes one message at a time. Raise `percent` where one source is expected to dominate, `last` for a bursty feed (a short burst for one patient isn't news), `percent: 0` to turn it off. [Traffic](../operate/monitoring.md#where-messages-arrive-traffic) names the keys. |

Only receiving counts for `active_within` and `active_by`. A destination can set its own `behind`.
The hours and deadlines are on ductus.yaml's [`timezone`](ductus-yaml.md#the-sites-time-zone),
by default the server's zone: on a server or container that runs on UTC, set it, or `09:00` is
UTC's ([nuance](../nuances/files.md#cron-and-monitor-times-are-on-the-sites-clock-the-servers-unless-you-set-timezone-level-2)).

**`empty_keys` is the one expectation that's on by default**, because it isn't an operations
choice: a key that reads nothing is a mistake in the config. An ordering key that reads empty puts
every such message in one lane, in one strict order (one patient's failing message then holds up
everyone's), and a dedupe key that reads empty checks nothing for duplicates; the messages still
flow, which is why it's easy to miss
([nuance](../nuances/ordering.md#an-empty-ordering-key-is-a-lane-of-its-own-level-2)). `ductus
validate` reads the keys from the interface's fixtures too, and warns before deploy (DUC207). For
a feed that takes days to reach 100 messages, say sooner:

```yaml
# interfaces/census/interface.yaml, in part
ordering: { key: PID-3.1 }
monitor:
  empty_keys: { last: 20 }        # judged from the 20th message on
```

Besides these, some states need no setting: a destination with messages waiting that has sent
nothing for a minute is **stalled**, one with quarantined messages is in **error**, an interface
whose code was stopped is **stopped**, and a paused destination is **paused** (never an alert).
The web UI, `ductus status` and Prometheus show them all
([what each state means](../nuances/monitoring.md#what-each-state-means-and-when-it-shows-level-2)).

## Who hears: `alert`

States become notifications only through the alert rules in ductus.yaml
([Alerts and owners](alerts.md)): a rule says which states alert, how badly, and to which
channels. [`alert`](../reference/config/interface.md#alert) on an interface adds recipients on top
of the rule's, or silences the interface:

```yaml
# interfaces/adt-in/interface.yaml, in part
alert:
  to: [lab-team, owner]     # channels from ductus.yaml, and/or whoever owns it
```

```yaml
# interfaces/new-feed/interface.yaml, in part
alert:
  mute: true                # half-built: alerts open and show, but nobody is told
```

`to: [owner]` reaches whoever the interface's (or the destination's) `owner` names
([who "owner" is](../nuances/alerts.md#who-owner-is-level-2)). `mute` sends nothing about this interface;
its alerts still open and show in the web UI, so nothing is hidden from people who look.
