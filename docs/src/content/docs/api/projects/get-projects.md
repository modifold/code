---
title: Search projects
description: Get list of approved projects (mods/modpacks)
order: 1
---

## GET /projects


Retrieves a paginated list of approved projects with filtering, sorting and search capabilities.
Supports filtering by project type, tags, game versions and search by title.

### Example Request

```bash
curl -X GET "https://api.modifold.com/projects?type=mod&sort=downloads&search=lighting&tags=Adventure&game_versions=0.5.0-pre.9.1&page=1&limit=20"
```

### Parameters

For backward compatibility, the legacy `loaders` query parameter is ignored.

| Name | In | Type | Required | Description |
| --- | --- | --- | --- | --- |
| type | query | string | no | Project type filter ("mod" or "modpack")<br>Allowed values: `mod`, `modpack` |
| sort | query | string | no | Sorting method - by downloads count (default) or creation date<br>Allowed values: `downloads`, `recent`<br>Default: `downloads` |
| search | query | string | no | Search by project title (partial match) |
| tags | query | string | no | Comma-separated list of tags (example: "Adventure,Optimization") |
| game_versions | query | string | no | Comma-separated list of supported game versions from GET /tags/game-versions (example: "0.5.0-pre.9.1,0.5.0-pre.9"). Early Access is not used. |
| page | query | integer | no | Page number for pagination<br>Default: `1`<br>Minimum: `1` |
| limit | query | integer | no | Number of projects per page<br>Default: `20`<br>Minimum: `1`<br>Maximum: `100` |

### Example Response

Status: `200`

```json
{
  "projects": [
    {
      "id": "123",
      "slug": "example-project",
      "title": "Better Lighting Mod",
      "summary": "Improves lighting and adds realistic shadows",
      "icon_url": "https://cdn.modifold.com/projects/FlmWzw/icon.webp",
      "downloads": 20,
      "show_players_last_14d": false,
      "players_last_14d": 0,
      "followers": 20,
      "color": "#067aff",
      "user_id": "string",
      "created_at": "2026-06-15T12:00:00.000Z",
      "updated_at": "2026-06-16T09:30:00.000Z",
      "project_type": "mod",
      "license": {
        "id": "123",
        "name": "MIT"
      },
      "tags": [
        "Adventure"
      ],
      "game_versions": [
        "0.8.3"
      ],
      "gallery": [
        {
          "url": "https://cdn.modifold.com/projects/FlmWzw/gallery-1.webp",
          "featured": 1
        }
      ],
      "owner": {
        "username": "alex",
        "slug": "alex",
        "avatar": "https://cdn.modifold.com/users/123/avatar.webp",
        "isVerified": 1,
        "activeProfileBadge": null,
        "type": "user",
        "profile_url": "/user/alex"
      }
    }
  ],
  "totalPages": 1,
  "currentPage": 1,
  "pagination": {
    "mode": "offset",
    "limit": 20,
    "hasMore": false,
    "nextCursor": null
  }
}
```

### Response Fields

| Field | Type | Description |
| --- | --- | --- |
| projects | Array<object> | List of approved projects matching the query |
| totalPages | integer | Total number of pages available |
| currentPage | integer | Current 1-based page index |
| pagination | object | Pagination metadata (`mode`, `limit`, `hasMore`, `nextCursor`) |

### Responses

| Status | Description |
| --- | --- |
| `200` | Successful response with paginated list of projects |
| `400` | Invalid query parameters (wrong type, page, limit, etc.) |
| `429` | Too many requests (rate limit exceeded) |
| `500` | Server error during database query |
