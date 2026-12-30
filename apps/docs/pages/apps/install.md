---
title: Installing, keys and webhooks
description: What an app's server does when a shop installs, changes or removes it.
---

## A shop installs the app

1. A person in the shop agrees to what the app asks for.
2. The browser goes to your install address with `?code=...`.
3. Your server exchanges the code for the API key of the shop.
4. Your server answers the browser with a page of yours.

A code works once, for {{apps.codeMinutes}} minutes, and only for your app. Exchange it on your server: the client secret must never reach a browser.

```bash
curl "$API/oauth/token" \
  --data-urlencode "grant_type=authorization_code" \
  --data-urlencode "client_id=$CLIENT_ID" \
  --data-urlencode "client_secret=$CLIENT_SECRET" \
  --data-urlencode "code=$CODE"
```

```json
{
  "access_token": "ecp_...",
  "token_type": "Bearer",
  "scope": "orders:read",
  "shop_id": "0199f3a2-7c1e-7d40-9b5a-3f2e8c6d1a70",
  "shop_name": "Lnen",
  "installation_id": "0199f3a2-7c1e-7d40-9b5a-3f2e8c6d1a73"
}
```

Store `installation_id` with the key. You need it when the shop removes the app.

`access_token` is an ordinary [API key](/api/keys/). It does not expire. Encrypt it where you store it: whoever has it can do everything the shop allowed.

{{exchangeErrors}}

## Webhooks of an app

An app has one signing secret for all shops. The webhook address and the events are those of the version that a shop agreed to. `shop_id` and `installation_id` in the body are the same as in the answer of the exchange. All else works as for [any other webhook](/webhooks/): the signature, the repeating, the events.

You choose the events when you register the app. You do not create webhooks in the shops. An event can arrive before you have exchanged the code. Answer it with `503` while you do not have the key of that shop: the platform sends it again.

## A shop removes the app

The key stops at once: `401 invalid_api_key`. Your webhook address gets one last event, also when you chose no events. If your server does not answer, it is repeated for about a day:

```json
{
  "id": "evt_0199f3a2-7c1e-7d40-9b5a-3f2e8c6d1a73",
  "type": "app.uninstalled",
  "created_at": "2026-11-02T09:31:12.408Z",
  "shop_id": "0199f3a2-7c1e-7d40-9b5a-3f2e8c6d1a70",
  "installation_id": "0199f3a2-7c1e-7d40-9b5a-3f2e8c6d1a73",
  "data": {}
}
```

Compare `installation_id` with the one you stored for this shop. Delete the key only when they are the same. This event can arrive late, after the shop installed the app again. It then has the old id, and the key you hold is the new one.

## Change an app

What an app asks for and what it says about itself is a version. A change of an app in the catalog is a new version and needs a new approval.

A shop keeps what it agreed to until a person there agrees to the new version. When the scopes, the events, the install address or the webhook address change, the shop sees that the app asks for something else. When a person agrees, the old key stops at once and your server gets a new code. `installation_id` stays the same.

Shops agree on different days, so for a while some use the old version and some the new one:

- Keep the old webhook address running until no shop uses it.
- When a shop agrees to another webhook address or other events, the messages that still wait for it are dropped. Read what you need through the API afterwards.

## If the key of a shop leaks

A person in that shop has to remove the app. This ends the key at once. When they install the app again, your server gets a new key. The key is not in the list under **Settings → Integrations → Developers**: that list has only the keys the shop made itself.

You cannot end the key from your side. A new client secret does not end it. Tell the shop at once what happened. If the keys of many shops leaked, ask the platform to stop the app: this ends its access in all shops.

## Secrets

Nobody can show you a lost secret. On the page of the app you can make a new one. The old one stops at once, so give the new one to your server right away.

One shop can register {{apps.most}} apps.
