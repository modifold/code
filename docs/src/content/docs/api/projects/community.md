---
title: Community actions
description: Recommendation impression and click events.
order: 2
---

Use the project ID in `{id}` on this page. Project endpoints use the normal rate limits.

## Recommendations

| Method and path | Contract |
| --- | --- |
| `GET /projects/{slug}/similar?limit=6` | Returns up to 12 similar public projects of the same type ranked by category overlap and recommendation quality. |
| `POST /projects/{id}/recommendation` | From a trusted site, send the signed `recommendation` value from the ranked catalog as `ticket`. Set `click` to true only for a project navigation. Returns 204. |

With analytics consent, the site reports an impression when at least half the card has been visible continuously for one second in a visible tab. Clicks may occur earlier. Each signal counts once per UTC day, project and daily keyed digest of IP and user agent. These signals inform ranking.