---
title: Update current user
description: Update current user's profile
order: 1
---

## PUT /users/me


Updates username, description, social links, avatar photo.
Requires authentication (JWT or API token).

- Avatar are uploaded as multipart files
- Social links are sent as JSON string or object
- Creator support links (`buy_me_a_coffee` and `ko_fi`) accept a username or full profile URL (`https://buymeacoffee.com/<username>` / `https://ko-fi.com/<username>`, 1–64 chars `[a-z0-9_-]`), or an empty string `""` to clear the link
- Only one creator support provider can be active at a time (sending both non-empty returns `400` with code `multiple_support_providers`; setting one clears the other)
- Keys `buy_me_a_coffee` and `ko_fi` inside `social_links` JSON are ignored and must be updated via the dedicated fields

> **Authentication:** Requires a Bearer token (`Authorization: Bearer YOUR_TOKEN`).

### Example Request

```bash
curl -X PUT "https://api.modifold.com/users/me" \
  -H "Authorization: Bearer YOUR_TOKEN" \
  -F "username=NewUserName" \
  -F "description=A detailed project description." \
  -F "social_links={\"youtube\":\"https://youtube.com/@user\",\"discord\":\"user#1234\"}" \
  -F "buy_me_a_coffee=username" \
  -F "avatar=@avatar.png"
```

### Request Body

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| username | string | no | New username |
| description | string | no | Bio/description |
| social_links | string | no | JSON string with social links (youtube, telegram, x, discord) |
| buy_me_a_coffee | string | no | Buy Me a Coffee username or profile URL (`""` to clear) |
| ko_fi | string | no | Ko-fi username or profile URL (`""` to clear) |
| avatar | string (binary) | no | New profile avatar (JPEG/PNG/GIF, max 20MB)<br>Format: `binary` |

### Example Response

Status: `200`

```json
{
  "id": "123",
  "username": "alex",
  "slug": "alex",
  "avatar": "https://cdn.modifold.com/users/123/avatar.webp",
  "cover": null,
  "description": "A detailed user bio.",
  "created_at": "2026-06-15T12:00:00.000Z",
  "isVerified": 1,
  "isRole": "user",
  "activeProfileBadge": null,
  "hytale_profile_uuid": null,
  "hytale_profile_username": null,
  "hytale_linked_at": null,
  "social_links": {
    "buy_me_a_coffee": "username"
  }
}
```

### Responses

| Status | Description |
| --- | --- |
| `200` | Profile updated successfully |
| `400` | No data provided for update or invalid input |
| `401` | Unauthorized (no valid token) |
| `429` | Too many requests (rate limit exceeded) |
| `500` | Server error |
