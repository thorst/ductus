# The archive's format

How the archive keeps an interface's messages (1.3.1), written down so that a site can read its own archive without Ductus: with `psql`, `base64` and the plain [`zstd`](https://github.com/facebook/zstd) tool, or a few lines in any language with a zstd library. What the archive is for and how to turn it on: [Retention and storage](../operate/retention.md#the-archive).

**This page is a promise; the tables aren't.** As [the schema](../schema.md) says of every table, the archive's tables can change in a release (a migration would carry the data over). The segment format can't change without a new `format` number, and a Ductus that writes a new format still reads every older one. Read through the REST API where it serves what you need (search, `GET /api/v1/search`, and an archived message, `GET /api/v1/archive/{interface}/{id}`, since 1.3.4: both audited); read the tables this way when you need the archive without a running engine (an audit, a migration off Ductus, a restore of a database backup on its own).

## What's where

Four tables, the first two partitioned by month (`archive_segments_202612`, `archive_index_202612`), described in [the schema](../schema.md#archive_segments):

- **`archive_segments`**: the messages, compressed. One row holds one interface's messages of one month, in `id` order, about 1 MB of them as received (fewer at the end of a quiet hour; one when a message is over 1 MB on its own).
- **`archive_index`**: a row per archived message: its `interface`, `message_id`, `received_at`, `ordering_key` (the MRN, for HL7 by default), `control_id` (MSH-10), `message_type` (MSH-9's message code and trigger event, `ADT^A08`), `status` when it was archived, and where it is: `segment_id`, `seg_offset`, `length`.
- **`archive_progress`**: a row per archiving interface: where it stands and how big it is.
- **`archive_months`** (1.3.3): each interface's part of each month, counted: what lets a month be dropped whole and the counts be read without a scan.

**An index row without a segment** (1.3.3): `segment_id` NULL means the message was archived without its payload, because its [payload window](../operate/retention.md#the-archives-windows) is `0` or had already passed when the archive reached it. The row still says the message came (who, what type, when, its status); there's nothing more to read.

**What the windows delete** (1.3.3) is gone from these tables: a segment once its newest message is past the longest payload window of the kinds it holds (`archive_segments.kinds`, `ADT^A08|1`: type and status), an index row once it's past its index window, and a whole month's two tables once every interface in it is past its longest index window. An index row whose segment was deleted keeps its `segment_id`, which no longer finds a row: its payload is gone, the same as NULL.

## A segment, format 1

`archive_segments.data` with `format` = `1` is **one zstd frame**, written at level 3 with zstd's content checksum on (so `zstd -d` refuses a damaged segment instead of returning wrong bytes). Uncompressed, it's each message in turn:

| bytes | what |
|---|---|
| 4 | The message's length in bytes, `n`: an unsigned 32-bit integer, little-endian. |
| `n` | The message as received: the same bytes as `messages.payload` (an HL7 message keeps its `\r` segment separators). |

repeated for every message in the segment, nothing before the first and nothing after the last. `archive_segments.messages` says how many there are and `raw_bytes` how many bytes the whole thing is uncompressed (lengths included). An index row's `seg_offset` is where its message's bytes start in the uncompressed segment, past its length (so the length is the 4 bytes before it), and `length` is `n`.

Every segment was decompressed and compared with what went in before it was written, in the same transaction as its index rows: an index row always points at a segment that holds its message.

## A segment, format 2: in the cold tier

`format` = `2` (1.3.6, the official build's cold tier) is a format-1 segment whose bytes were moved to an object store: `data` is empty, and **the object holds exactly what `data` held** (the same zstd frame). Where it is: `cold_store` (the store's name in ductus.yaml's [`cold_stores`](../operate/retention.md#the-cold-tier)) and `cold_key`, the object's key in that store:

```text
<interface>/<yyyy-mm>/<segment id>.dseg        e.g. adt-in/2026-09/48213.dseg
```

under the store's `prefix` when it has one, the month being the segment's partition's (its first message's). Read one with the store's own tools (`aws s3 cp`, `az storage blob download`, or a plain copy from the folder) and then as format 1: the index rows still point into it with `seg_offset` and `length`.

```bash
# The same message as above, its segment in a folder store at /mnt/archive/ductus.
read -r KEY OFF LEN < <(psql -tA -c "SELECT s.cold_key, i.seg_offset, i.length FROM archive_index i
                                     JOIN archive_segments s ON s.id = i.segment_id AND s.received_from <= i.received_at
                                     WHERE i.interface = 'arch' AND i.control_id = 'H1234'" | tr '|' ' ')
zstd -dc "/mnt/archive/ductus/$KEY" >segment
tail -c +$((OFF + 1)) segment | head -c "$LEN" | tr '\r' '\n' | head -3
```

Where the store keeps versions, `cold_version` is the object's (1.3.8): ask for it by name (`aws s3api get-object --version-id`) if a delete marker hides the object. `lock_until` is the date its store holds it until (WORM), NULL when it isn't locked.

A segment is written to its store, read back and compared before its row says format 2, so a row in format 2 always names an object that held its bytes when it moved. (The enterprise repository's `demo-cold.sh` reads a moved segment this way with the plain `zstd` tool.)

## Reading one message

The segment and the place from the index (here by control id; by `ordering_key` and `received_at` for a patient's messages, which is what the index is for):

```bash
# One message, by its MSH-10, read with psql, base64 and zstd.
read -r SEG OFF LEN < <(psql -tA -c "SELECT segment_id, seg_offset, length FROM archive_index
                                     WHERE interface = 'arch' AND control_id = 'H1234'" | tr '|' ' ')
psql -tA -c "SELECT encode(data, 'base64') FROM archive_segments WHERE id = $SEG" | base64 -d | zstd -dc >segment
tail -c +$((OFF + 1)) segment | head -c "$LEN" | tr '\r' '\n' | head -3
```

```text
MSH|^~\&|EPIC|EAST|DUCTUS|EAST|202611250800||ADT^A08^ADT_A01|H1234|P|2.5.1
EVN|A08|202611250800
PID|1||1000034^^^EAST^MR||4E09957^AB4B3A^Q||19740214|F|||1334 0EAF1DE8 ST^^EAST^PA^19234||555-1234
```

(`scripts/demo-archive.sh` runs these lines and compares what they read with the message in the hot store.)

## Reading a whole segment

Every message in it, in order, in Python with the [`zstandard`](https://pypi.org/project/zstandard/) package:

```python
import struct, zstandard

def messages(data: bytes):
    """The messages of one format-1 segment (archive_segments.data), as received."""
    raw = zstandard.ZstdDecompressor().decompress(data)  # checks the frame's checksum
    at = 0
    while at < len(raw):
        (n,) = struct.unpack_from("<I", raw, at)
        yield raw[at + 4 : at + 4 + n]
        at += 4 + n
```

The `n`th message read this way is the one whose index row has the `n`th smallest `seg_offset` in that segment, and messages are in `id` order, so `message_id` pairs them up as well.

## What it costs

Measured on 40,000 messages of each kind (planning, 2026-12-25), as received and in a segment, with the index row and its two indexes on top (164 bytes there; 200 over 51 million messages, 1.3.10):

| messages | as received | in a segment | ratio |
|---|---|---|---|
| ADT | 1,443 B | 330 B | 4.4x |
| Lab results | 1,676 B | 235 B | 7.1x |
| Clinical notes | 7,074 B | 1,706 B | 4.1x |
| Random bytes (the worst case) | 2,531 B | 1,544 B | 1.6x |

Compressing runs at 150 to 350 MB/s, decompressing at 800 to 1,700 MB/s, on one core. Reading one message back decompresses its whole segment: 2.4 ms for a segment of 2,000 ADT messages, 15 ms for clinical notes. Why segments and not each message compressed alone: zstd finds repetition only within what it compresses together, and a feed's messages repeat each other (the same MSH, the same segment names, the same facility codes). An ADT message alone took 904 bytes (1.6x); in a segment, 330. A dictionary trained on the feed brought one message alone to 358 bytes, close to a segment, but it would have to be trained for each feed, kept as long as anything compressed with it, and handed to anyone reading the archive; a segment needs nothing but zstd.
