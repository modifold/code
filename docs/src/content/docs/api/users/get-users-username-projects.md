---
title: Get user projects
description: Get paginated list of user's approved projects
order: 2
---

## GET /users/{username}/projects


Returns list of approved projects where the user is either owner or member.
Sorted by downloads descending by default.
Public endpoint — no authentication required.

### Example Request

```bash
curl -X GET "https://api.modifold.com/users/string/projects?page=1&limit=20"
```

### Parameters

| Name | In | Type | Required | Description |
| --- | --- | --- | --- | --- |
| username | path | string | yes | User's username or slug |
| page | query | integer | no | Page number<br>Default: `1`<br>Minimum: `1` |
| limit | query | integer | no | Items per page<br>Default: `20`<br>Minimum: `1`<br>Maximum: `100` |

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
      "created_at": "2026-06-15T12:00:00.000Z",
      "updated_at": "2026-06-16T09:30:00.000Z",
      "project_type": "mod",
      "tags": [
        "Adventure"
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
  "totalProjects": 1,
  "totalDownloads": 20,
  "currentPage": 1,
  "sort": "downloads",
  "pagination": {
    "mode": "offset",
    "limit": 20,
    "hasMore": false,
    "nextCursor": null
  }
}
```

### Responses

| Status | Description |
| --- | --- |
| `200` | List of projects |
| `400` | Invalid page or limit parameters |
| `429` | Too many requests (rate limit exceeded) |
| `500` | Server error |
