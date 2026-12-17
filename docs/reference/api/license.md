# License

Which build runs, and the license file it reads (the official build's paid features).

## `GET /api/v1/license`

The license: this build's edition, what the installed file grants, and a banner's sentence when it's ending (within 30 days) or has ended. Nothing stops messages either way: a lapsed license only locks changes to paid features' settings. Any signed-in caller (every page shows the banner).

**Who may call it:** anyone signed in (a person or a token).

**Answers**

- `200` (application/json): [`LicenseStatus`](#licensestatus)

## `PUT /api/v1/license`

Install a license file: checked by this build, kept in the database (every engine on it reads the same one), and in force at once. Refused (422, saying why) when this build doesn't accept it: the community edition takes none, and a file that's damaged, not signed by Ductus or already ended is refused by the official build. Admin.

**Who may call it:** an admin.

**Body** (application/json): [`InstallLicense`](#installlicense)

**Answers**

- `200` (application/json): [`LicenseStatus`](#licensestatus)
- `422` (application/json): [`ErrorBody`](#errorbody)

## Shapes

The JSON bodies the operations above take and return.

### `ErrorBody`

| Field | Type | |
|---|---|---|
| `error` | text | What went wrong, in plain words. |

### `InstallLicense`

| Field | Type | |
|---|---|---|
| `file` | text | The license file's whole text, as received (it's JSON; its signature covers what it grants). |

### `License`

What a license file grants: what its signature covers, as the build that checked it read it. The file format is the official build's (served unchanged, later, by the customer site).

| Field | Type | |
|---|---|---|
| `customer` | text | Who it's for, as the site shows it. |
| `expires` (optional) | time (RFC 3339) or null | When it ends. None: it doesn't. |
| `features` | list of text | The paid features it turns on (`failover`, `clustering`, …). |
| `id` | text | Its id, `lic_…`: the same file installed twice is one license. |
| `issued` | time (RFC 3339) |  |
| `production_nodes` | number | Production engines it covers (engines outside production need none). |

### `LicenseState`

Where the license stands.

`none`, `valid`, `ending`, `lapsed`, `refused`

### `LicenseStatus`

The license, as the page shows it.

| Field | Type | |
|---|---|---|
| `banner` (optional) | text or null | A sentence for every page's banner, when someone should act. None: nothing to do. |
| `days_left` (optional) | number or null | Whole days until it ends (negative once it has). None: no end, or no license. |
| `edition` | text | This build: `community`, or the official build's name. |
| `installed_at` (optional) | time (RFC 3339) or null |  |
| `installed_by` (optional) | text or null |  |
| `license` (optional) | [`License`](#license) or null |  |
| `refused` (optional) | text or null | Why the installed file isn't accepted (`refused`). |
| `state` | [`LicenseState`](#licensestate) |  |
| `takes_licenses` | true or false | Whether this build has paid features to license (false: the community edition). |

