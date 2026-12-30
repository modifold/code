---
title: Get a user
description: Get public user profile by username/slug
order: 3
---

## GET /users/{username}


Returns public information about a user (profile, stats, social links).
Sensitive data (email, etc.) is excluded.
Public endpoint — no authentication required.

### Example Request

```bash
curl -X GET "https://api.modifold.com/users/string"
```

### Parameters

| Name | In | Type | Required | Description |
| --- | --- | --- | --- | --- |
| username | path | string | yes | Username or slug |

### Example Response

Status: `200`

```json
{
  "id": "123",
  "username": "alex",
  "experience": {"xp": 140, "live_xp": 165, "pending_delta": 25, "level": 1, "next_level": 2, "start": 100, "next": 300, "next_update_at": "2027-01-04T00:00:00Z", "rates": {"view": 1, "download": 1, "like": 5, "project": 5, "subscriber": 3}, "breakdown": {"views": 80, "downloads": 40, "likes": 6, "projects": 2, "subscribers": 5}},
  "slug": "alex",
  "description": "A detailed user bio.",
  "avatar": "https://cdn.modifold.com/users/123/avatar.webp",
  "cover": null,
  "created_at": "2026-06-15T12:00:00.000Z",
  "isVerified": 1,
  "isRole": "user",
  "activeProfileBadge": null,
  "hytale_profile_uuid": null,
  "hytale_profile_username": null,
  "hytale_linked_at": null,
  "subscribers": 20,
  "subscriptions": 20,
  "social_links": {
    "buy_me_a_coffee": "username"
  }
}
```

When configured by the user, `social_links` may include `buy_me_a_coffee` or `ko_fi`.

Modifold XP starts at level 0 (`50 * level * (level + 1)` threshold per level, scaling past level 100) and settles weekly (Mondays 00:00 UTC) with `pending_delta` showing upcoming gains or deductions. XP is calculated from active approved public projects and non-banned users: +1 XP per view, +1 XP per download, +5 XP per like, +5 XP per published project, and +3 XP per profile subscriber. Deleting, hiding, archiving, or transferring a project or losing likes/subscribers deducts the corresponding XP at the next weekly update.

### Response Fields

| Field | Type | Description |
| --- | --- | --- |
| id | string | Permanent user ID |
| username | string | Display username |
| slug | string | Profile URL slug |
| description | string | User bio (Nullable) |
| avatar | string | Avatar image URL (Nullable) |
| cover | string | Profile cover image URL (Nullable) |
| isVerified | integer | Verification status (`0` or `1`) |
| isRole | string | Account role |
| activeProfileBadge | object | Visible profile badge metadata (Nullable) |
| hytale_profile_uuid | string | Linked Hytale profile UUID (Nullable) |
| hytale_profile_username | string | Linked Hytale username (Nullable) |
| hytale_linked_at | string | Hytale link timestamp (Nullable) |
| subscribers | integer | Follower count |
| subscriptions | integer | Following count |
| social_links | object | Social links and optional creator support handle (`buy_me_a_coffee` or `ko_fi`) |
| created_at | string | ISO-8601 registration timestamp |

### Responses

| Status | Description |
| --- | --- |
| `200` | User profile |
| `404` | User not found |
| `500` | Server error |
