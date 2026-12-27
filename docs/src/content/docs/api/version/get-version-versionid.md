---
title: Get a version
description: Get a project version directly by its version ID.
order: 101
---

## GET /version/{versionId}


Returns a project version without requiring the parent project slug or ID. Public requests can access approved versions. Project owners, team members with version permissions, moderators, and administrators can also access non-public version states when authenticated.

> Legacy `/v2/version/{versionId}` remains temporarily available as a deprecated compatibility alias. New integrations should use `/version/{versionId}`.

### Example Request

```bash
curl -X GET "https://api.modifold.com/version/UddlN6L4"
```

### Parameters

| Name | In | Type | Required | Description |
| --- | --- | --- | --- | --- |
| versionId | path | string | yes | Unique version ID |

### Example Response

Status: `200`

```json
{
  "id": "UddlN6L4",
  "project_id": "FlmWzw",
  "version_number": "1.0.0",
  "downloads": 20,
  "changelog": "Initial release",
  "release_channel": "release",
  "game_versions": [
    "0.5.0-pre.9.1"
  ],
  "file_url": "https://cdn.modifold.com/projects/FlmWzw/example.jar",
  "file_size": 1870358,
  "created_at": "2026-06-15T00:00:00.000Z",
  "download_url": "https://cdn.modifold.com/projects/FlmWzw/example.jar",
  "file_sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
  "hashes": {
    "sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
  },
  "primary_file": {
    "url": "https://cdn.modifold.com/projects/FlmWzw/example.jar",
    "size": 1870358,
    "primary": true,
    "hashes": {
      "sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    }
  },
  "files": [
    {
      "url": "https://cdn.modifold.com/projects/FlmWzw/example.jar",
      "size": 1870358,
      "primary": true,
      "hashes": {
        "sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
      }
    }
  ],
  "dependencies": [
    {
      "project_id": "abc123",
      "project_slug": "mermaids",
      "project_title": "Mermaids",
      "project_icon_url": "https://cdn.modifold.com/projects/abc123/icon.webp",
      "project_type": "mod",
      "version_id": "oCK3bg",
      "version_number": "1.0.0",
      "dependency_type": "required",
      "file_url": "https://cdn.modifold.com/projects/abc123/mermaids-1.0.0.jar",
      "file_size": 524288,
      "file_sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
      "hashes": {
        "sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
      },
      "download_url": "https://cdn.modifold.com/projects/abc123/mermaids-1.0.0.jar",
      "primary_file": {
        "url": "https://cdn.modifold.com/projects/abc123/mermaids-1.0.0.jar",
        "size": 524288,
        "primary": true,
        "hashes": {
          "sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        }
      },
      "files": [
        {
          "url": "https://cdn.modifold.com/projects/abc123/mermaids-1.0.0.jar",
          "size": 524288,
          "primary": true,
          "hashes": {
            "sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
          }
        }
      ]
    }
  ]
}
```

> Note: `file_sha256` is `null` and `hashes` is `{}` when no SHA-256 hash is stored for a file, or when a dependency file is not publicly available.

### Response Fields

| Field | Type | Description |
| --- | --- | --- |
| id | string | Unique version ID |
| project_id | string | Parent project ID |
| version_number | string | Version number string |
| downloads | integer | Total downloads for this version |
| changelog | string | Version changelog (Nullable) |
| release_channel | string | `release`, `beta`, or `alpha` |
| game_versions | Array<string> | Supported Hytale game versions |
| file_url | string | Primary file URL (Nullable) |
| download_url | string | Alias for `file_url` (Nullable) |
| file_size | integer | Primary file size in bytes (Nullable) |
| file_sha256 | string | 64-character lowercase SHA-256 hex digest (Nullable) |
| hashes | object | Map of available file hashes (`{ sha256 }`) |
| primary_file | object | Primary file metadata (`url`, `size`, `primary`, `hashes`) (Nullable) |
| files | Array<object> | List of version files with `url`, `size`, `primary`, and `hashes` |
| dependencies | Array<object> | Resolved dependencies with project, version, and file metadata |
| created_at | string | ISO-8601 creation timestamp |

### Responses

| Status | Description |
| --- | --- |
| `200` | Version details |
| `404` | Version not found or not visible to the current user |
| `500` | Server error during database query |