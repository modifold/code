---
title: Get details of a specific project version
description: Get details of a specific project version
order: 9
---

## GET /projects/{slug}/version/{version_number}


Retrieves detailed information about a specific version of the project by its ID.
Includes parsed game versions as an array, and file information as an array of objects.

### Example Request

```bash
curl -X GET "https://api.modifold.com/projects/example-project/version/UddlN6L4"
```

### Parameters

| Name | In | Type | Required | Description |
| --- | --- | --- | --- | --- |
| slug | path | string | yes | Project slug or project ID |
| version_number | path | string | yes | Unique version ID (not version number string) |

### Example Response

Status: `200`

```json
{
  "id": "123",
  "project_id": "string",
  "version_number": "1.0.0",
  "downloads": 20,
  "changelog": "Initial release",
  "release_channel": "release",
  "game_versions": [
    "0.5.0-pre.9.1",
    "0.5.0-pre.9"
  ],
  "file_url": "https://cdn.modifold.com/projects/FlmWzw/example-1.0.0.jar",
  "file_size": 1870358,
  "created_at": "2026-06-15T12:00:00.000Z",
  "download_url": "https://cdn.modifold.com/projects/FlmWzw/example-1.0.0.jar",
  "file_sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
  "hashes": {
    "sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
  },
  "primary_file": {
    "url": "https://cdn.modifold.com/projects/FlmWzw/example-1.0.0.jar",
    "size": 1870358,
    "primary": true,
    "hashes": {
      "sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    }
  },
  "files": [
    {
      "url": "https://cdn.modifold.com/projects/FlmWzw/example-1.0.0.jar",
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

### Response Fields

| Field | Type | Description |
| --- | --- | --- |
| id | string | Unique version ID |
| project_id | string | Parent project ID |
| version_number | string | Version number string |
| downloads | integer | Version download count |
| changelog | string | Version changelog (Nullable) |
| release_channel | string | `release`, `beta`, or `alpha` |
| game_versions | Array<string> | Supported Hytale game versions |
| file_url | string | Primary file URL (Nullable) |
| download_url | string | Alias for `file_url` (Nullable) |
| file_sha256 | string | 64-character lowercase SHA-256 hex digest (Nullable) |
| hashes | object | Map of available file hashes (`{ sha256 }`) |
| primary_file | object | Primary file metadata (`url`, `size`, `primary`, `hashes`) (Nullable) |
| files | Array<object> | List of version files with `url`, `size`, `primary`, and `hashes` |
| dependencies | Array<object> | Version dependencies with resolved file and hash metadata |

### Responses

| Status | Description |
| --- | --- |
| `200` | Version details successfully retrieved |
| `404` | Project or version not found |
| `500` | Server error during database query |
