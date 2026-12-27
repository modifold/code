---
title: Overview
description: Direct version lookup endpoints.
order: 100
---

## Endpoints

All version endpoints are served directly under `https://api.modifold.com/version` without a version prefix. Legacy `/v2/version/*` paths remain temporarily active as deprecated compatibility aliases.

| Method | Path | Summary |
| --- | --- | --- |
| `GET` | [`/version/{versionId}`](/api/version/get-version-versionid) | Get a version directly by its ID |