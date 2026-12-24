---
title: Modpack Format (.mfpack)
description: Technical specification of the .mfpack archive format for Hytale modpacks in Modifold Launcher.
order: 200
---

The Modifold modpack format (`.mfpack`) is a lightweight ZIP-based archive format used by **Modifold Launcher** to distribute and install Hytale modpacks.

Instead of bundling mod binaries inside the archive, a `.mfpack` file stores a JSON manifest (`modifold.index.json`) with verified CDN download links and SHA-256 checksums, plus an optional `overrides/` directory for configs, prefabs, starter worlds, or local files.

---

## Storage & Limits

A `.mfpack` file must be a standard UTF-8 ZIP archive with the `.mfpack` extension (MIME type `application/vnd.modifold.mfpack+zip`).

| Limit | Value |
| --- | --- |
| Maximum `.mfpack` archive size | `256 MB` |
| Maximum manifest size | `8 MB` |
| Maximum entries in archive | `4,096` |
| Maximum single downloaded file | `512 MB` |
| Maximum total download size | `16 GB` |
| Maximum single override file | `128 MB` |
| Maximum total overrides size | `256 MB` |

Encrypted ZIP entries, symlinks, and special Unix file types are forbidden.

---

## Archive Structure

```text
my-modpack.mfpack
├── modifold.index.json
└── overrides/
    ├── Config/
    │   └── my-mod.json
    ├── Prefabs/
    │   └── my-build/
    ├── Saves/
    │   └── starter-world/
    └── Mods/
        └── local-addon.jar
```

The manifest must be placed at the root of the ZIP archive as `modifold.index.json` (legacy `manifest.json` is also accepted).

---

## Manifest Fields

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `formatVersion` | `number` | Yes | Format version. Currently `1`. If a pack has `formatVersion > 1`, launchers must prompt the user to update Modifold Launcher. |
| `game` | `string` | Yes | Target game identifier. Must be `"hytale"`. |
| `versionId` | `string` | Yes | Unique version identifier for this modpack release (1–128 chars). |
| `name` | `string` | Yes | Human-readable modpack name (1–80 chars). |
| `packId` | `string` | No | Optional stable slug/ID used to match updates against an already installed pack. |
| `summary` | `string` | No | Short modpack description. |
| `dependencies` | `object` | No | Target Hytale branch and game version (see below). |
| `files` | `array` | Yes | List of downloadable files to install into `UserData/`. |

---

## `files[]` Specification

Each object in `files` describes a file to download and verify before placing it inside the instance's `UserData/` directory.

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `path` | `string` | Yes | Destination path relative to `UserData/`. Must start with `Mods/`, `Prefabs/`, `Saves/`, or `Config/`. Mod files must sit directly inside `Mods/` (no subdirectories). |
| `hashes` | `object` | Yes | Must include `sha256` (64 lowercase/uppercase hex characters). |
| `fileSize` | `number` | Yes | Exact file size in bytes (`1` to `536,870,912`). |
| `downloads` | `string[]` | Yes | 1–8 HTTPS URLs conforming to RFC 3986 (no unencoded spaces or control characters). Launchers try URLs in order as fallbacks. |
| `optional` | `boolean` | No | Defaults to `false`. When `true`, the launcher prompts the user to choose which optional files to install. |
| `modifold` | `object` | No | Optional catalog metadata (`projectId`, `slug`, `versionId`, `versionNumber`, `title`, `iconUrl`). |

### Download Allowlist & Verification

For security, `.mfpack` enforces a strict host allowlist:

- Every URL in `downloads` **must** use `https://` and point to **`cdn.modifold.com`**.
- URLs must not contain credentials, ports, query strings, fragments, unencoded spaces, or illegal RFC 3986 characters.
- Third-party hosts (such as GitHub, GitLab, or arbitrary mirrors) are rejected.
- Every downloaded file is verified against both `fileSize` and `hashes.sha256` before being committed to the instance.
- When `modifold.versionId` is present, the launcher verifies the file size, SHA-256 checksum, and download URL against `GET /v2/version/{versionId}`.

### Path Security Rules

All paths in `files[]` and `overrides/` are validated before extraction:

- Must be relative and must not start with `/`, `\`, or a Windows drive prefix (`C:\`).
- Must not contain `..`, `.`, empty segments, control characters, or `: < > " | ? *`.
- Must not end with `.` or a space, and must not use Windows reserved names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`).
- Duplicate or colliding paths (including `.jar` vs `.jar.disabled`) are rejected.

---

## `dependencies`

The `dependencies` object specifies the Hytale branch and game version the modpack targets:

```json
"dependencies": {
  "branch": "release",
  "hytale": "0.8.3"
}
```

- `branch`: Hytale release channel (e.g. `"release"`, `"pre-release"`).
- `hytale`: Target Hytale version (e.g. `"0.8.3"` or `"0.8.x"`).

> **Forward compatibility:** Unknown keys inside `dependencies` may be introduced in future versions. Launchers should ignore unrecognized keys gracefully rather than failing import.

---

## `overrides/`

The `overrides/` directory contains files copied directly into the instance's `UserData/` folder during installation (such as mod configuration files, custom prefabs, starter worlds, or local mods).

- Paths inside `overrides/` must follow the same `Mods/`, `Prefabs/`, `Saves/`, or `Config/` structure and path safety rules as `files[]`.
- Existing user worlds (`Saves/`) and modified user files are never silently overwritten.
- When exporting from Modifold Launcher, hidden dotfiles, logs, caches, crash reports, and sensitive credential/token files are automatically excluded.
- Because Hytale runs all mods on the server (including single-player worlds), `.mfpack` uses a single `overrides/` directory without client/server environment splits.

---

## Complete Example

```json
{
  "formatVersion": 1,
  "game": "hytale",
  "packId": "cozy-exploration",
  "versionId": "1.0.0",
  "name": "Cozy Exploration Pack",
  "summary": "Exploration mods, QoL tweaks, and custom prefabs",
  "dependencies": {
    "branch": "release",
    "hytale": "0.8.3"
  },
  "files": [
    {
      "path": "Mods/endless-leveling-1.2.0.jar",
      "hashes": {
        "sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
      },
      "fileSize": 1843200,
      "downloads": [
        "https://cdn.modifold.com/projects/endless-leveling/versions/1.2.0/endless-leveling-1.2.0.jar"
      ],
      "modifold": {
        "projectId": "ab12cd34",
        "slug": "endless-leveling",
        "versionId": "ef56gh78",
        "versionNumber": "1.2.0",
        "title": "Endless Leveling"
      }
    },
    {
      "path": "Mods/ambient-particles-0.4.0.jar",
      "hashes": {
        "sha256": "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"
      },
      "fileSize": 420100,
      "downloads": [
        "https://cdn.modifold.com/projects/ambient-particles/versions/0.4.0/ambient-particles-0.4.0.jar"
      ],
      "optional": true,
      "modifold": {
        "projectId": "ij90kl12",
        "slug": "ambient-particles",
        "versionId": "mn34op56",
        "versionNumber": "0.4.0",
        "title": "Ambient Particles"
      }
    }
  ]
}
```
