---
title: Search projects
description: Get list of approved projects (mods, worlds, prefabs)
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
| type | query | string | no | Project type filter<br>Allowed values: `mod`, `world`, `prefab` |
| sort | query | string | no | `recommended` (default), `downloads`, `recent` or `updated` |
| search | query | string | no | Search by project title (partial match) |
| tags | query | string | no | Comma-separated list of tags (example: "Adventure,Optimization"). Including `Library` also matches explicitly marked technical libraries. |
| exclude_tags | query | string | no | Comma-separated list of tags to exclude (example: "Library,Cursed"). Excluding `Library` also excludes explicitly marked technical libraries. |
| game_versions | query | string | no | Comma-separated list of supported game versions from GET /tags/game-versions (example: "0.5.0-pre.9.1,0.5.0-pre.9"). Early Access is not used. |
| libraries | query | string | no | `only` selects explicitly marked technical libraries; `include` keeps them in ordinary browsing. Otherwise ordinary browsing hides them unless searching, filtering by dependency, or selecting the `Library` tag. |
| snapshot | query | string | no | Reuse the recommended response’s `pagination.snapshot` when changing page. Valid for two hours with the same filters and viewer. |
| cursor | query | string | no | Alternatively pass `pagination.nextCursor` with the same filters, viewer, order and sort. |
| page | query | integer | no | Page number for pagination<br>Default: `1`<br>Minimum: `1` |
| limit | query | integer | no | Number of projects per page<br>Default: `20`<br>Minimum: `1`<br>Maximum: `50` |

### Recommendations

Pass a bearer token for personalization based on your liked categories and favorite authors. An exact title or slug takes precedence during search. Like volume, Bayesian like-to-exposure rate, 14-day like velocity, weekly downloads, smoothed CTR, release freshness, cold-start exploration and a small linked Hytale account tie-breaker inform the ranking. The feed mixes authors and categories and reserves one in five slots for discovery. Author level does not determine the order.

Visibility is checked on every request. Hidden items can leave a shorter page. On `409`, restart at page one without the expired or mismatched snapshot. A search result has no recommendation ticket. See [community actions](/api/projects/community) for event reporting.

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
