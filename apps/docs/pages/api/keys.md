---
title: Keys and scopes
description: What each scope opens, and how to create, store and revoke a key.
---

A key belongs to one shop and one program. The shop comes from the key, so you never send it.

Send the key in the header `Authorization: Bearer ecp_...`.

## Scopes

A key can do only what its scopes name. `write` includes `read`.

{{scopes}}

The reference names the scope of every request. Where it names several, one of them is enough.

A key without the scope gets `403 missing_scope`. A request that no key can make gets `403 not_for_apps`.

## Rules for a key

- One key for each program. You can then revoke one without stopping the others.
- Choose only the scopes the program needs.
- Keep it on a server. Do not put it into a web page, a phone app or a repository. A browser on another site cannot call the API anyway.
- A shop can have at most {{keys.active}} keys at a time.
- The scopes of a key cannot change. Create a new key, switch the program over, then revoke the old one.

## If a key leaks

Go to **Settings → Integrations → Developers** and click **Revoke** next to the key. Its next request gets `401 invalid_api_key`.

The key of an app is not in that list. Remove the app under **Apps** instead: see [If the key of a shop leaks](/apps/install/#if-the-key-of-a-shop-leaks).

Then look for what it changed, in two places. Both name the key.

- The **activity log** of the shop, filtered by the key.
- The **history of each order** it could have worked on. Some work on an order, such as a note or a cancelled label, is only there.

Reading is not in either of them. If the key could read orders or customers, treat it as a leak of personal data.
