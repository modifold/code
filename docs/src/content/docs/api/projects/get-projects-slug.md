---
title: Get a project
description: Get full project details by slug or ID
order: 15
---

## GET /projects/{slug}


Returns complete information about a project including metadata, versions, gallery images, team members, and like status.
Some fields (is_liked) depend on authentication.

### Example Request

```bash
curl -X GET "https://api.modifold.com/projects/example-project"
```

The project ID can be used instead of the slug:

```bash
curl -X GET "https://api.modifold.com/projects/FlmWzw"
```

### Parameters

| Name | In | Type | Required | Description |
| --- | --- | --- | --- | --- |
| slug | path | string | yes | Unique project slug or project ID |

### Example Response

Status: `200`

```json
{
  "id": "123",
  "slug": "example-project",
  "project_type": "mod",
  "title": "Better Lighting Mod",
  "summary": "Improves lighting and adds realistic shadows",
  "description": "A detailed project description.",
  "visibility": "public",
  "issues_enabled": true,
  "issues_count": 3,
  "created_at": "2026-06-15T12:00:00.000Z",
  "updated_at": "2026-06-16T09:30:00.000Z",
  "status": "approved",
  "license": {
    "id": "123",
    "name": "MIT"
  },
  "issue_url": "https://github.com/example/issues",
  "source_url": "https://github.com/example/repo",
  "wiki_url": "https://github.com/example/wiki",
  "discord_url": "https://discord.gg/example",
  "hytale_wiki_slug": "example-project",
  "hytale_wiki_url": "https://wiki.hytalemodding.dev/mod/example-project",
  "icon_url": "https://cdn.modifold.com/projects/FlmWzw/icon.webp",
  "downloads": 20,
  "show_players_last_14d": false,
  "players_last_14d": 0,
  "followers": 20,
  "color": "#067aff",
  "game_versions": [
    "0.8.3"
  ],
  "versions": [
    {
      "id": "UddlN6L4",
      "version_number": "1.0.0",
      "changelog": "Initial release",
      "release_channel": "release",
      "file_url": "https://cdn.modifold.com/projects/FlmWzw/example-1.0.0.jar",
      "file_size": 1870358,
      "game_versions": [
        "0.8.3"
      ],
      "downloads": 20,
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
      ]
    }
  ],
  "versions_pagination": {
    "limit": 20,
    "offset": 0,
    "returned": 1,
    "has_more": false,
    "next_offset": null
  },
  "gallery": [
    {
      "id": "123",
      "url": "https://cdn.modifold.com/projects/FlmWzw/gallery-1.webp",
      "raw_url": "https://cdn.modifold.com/projects/FlmWzw/gallery-1.webp",
      "title": "Better Lighting Mod",
      "description": "A detailed project description.",
      "ordering": 1,
      "featured": true
    }
  ],
  "tags": "Adventure",
  "user_id": "123",
  "showProjectBackground": true,
  "show_owner_as_author": false,
  "owner": {
    "id": "123",
    "user_id": "123",
    "username": "alex",
    "slug": "alex",
    "avatar": "https://cdn.modifold.com/users/123/avatar.webp",
    "isVerified": 1,
    "activeProfileBadge": null,
    "role": "Owner",
    "type": "user",
    "profile_url": "/user/alex",
    "totalProjects": 4,
    "totalDownloads": 1250
  },
  "original_author": {
    "id": "123",
    "user_id": "123",
    "username": "alex",
    "slug": "alex",
    "avatar": "https://cdn.modifold.com/users/123/avatar.webp",
    "isVerified": 1,
    "activeProfileBadge": null,
    "role": "Owner",
    "type": "user",
    "profile_url": "/user/alex"
  },
  "organization": null,
  "disclosures": null,
  "archive": null,
  "members": [
    {
      "user_id": "123",
      "role": "Owner",
      "status": "accept",
      "username": "alex",
      "slug": "alex",
      "avatar": "https://cdn.modifold.com/users/123/avatar.webp",
      "isVerified": 1,
      "activeProfileBadge": null
    }
  ],
  "mod_jam_participations": [],
  "is_liked": true,
  "permissions": {
    "is_owner": true,
    "can_manage_collaborators": true,
    "can_manage_invites": true,
    "can_edit_members": true,
    "can_remove_members": true,
    "can_edit_details": true,
    "can_edit_body": true,
    "can_edit_gallery": true,
    "can_manage_versions": true,
    "can_upload_versions": true,
    "can_edit_versions": true,
    "can_delete_versions": true,
    "can_view_analytics": true,
    "can_delete_project": true
  }
}
```

### Response Fields

| Field | Type | Description |
| --- | --- | --- |
| id | string | Permanent project ID |
| slug | string | Human-readable project slug |
| project_type | string | `mod`, `world`, or `prefab` |
| title | string | Project display title |
| summary | string | Short project summary |
| description | string | Full markdown project description |
| visibility | string | `public`, `unlisted`, or `private` |
| issues_enabled | boolean | Whether project issues are enabled |
| issues_count | integer | Number of open/visible project issues |
| downloads | integer | Total project downloads |
| followers | integer | Total followers/likes |
| game_versions | Array<string> | Supported Hytale game versions |
| versions | Array<object> | Published project versions including `download_url`, `file_sha256`, `hashes`, `primary_file`, and `files` |
| versions_pagination | object | Pagination metadata for `versions` (`limit`, `offset`, `returned`, `has_more`, `next_offset`) |
| gallery | Array<object> | Gallery images ordered by `ordering` |
| owner | object | Project owner summary |
| members | Array<object> | Project team members and roles |
| is_library | boolean | Explicit technical library classification for mods |
| is_liked | boolean | Whether the authenticated user liked the project |
| permissions | object | Action permissions for the current user |

### Responses

| Status | Description |
| --- | --- |
| `200` | Project details |
| `404` | Project not found |
| `500` | Server error during data fetching |
