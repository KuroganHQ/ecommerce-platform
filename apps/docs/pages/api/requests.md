---
title: Paging, repeating, limits
description: How to read long lists, repeat a request safely, and stay within the limits.
---

## Money, time and text

- Money is a whole number of the smallest unit: `129000` with `CZK` is 1 290 Kč. The field is called `amount_minor` or ends with `_minor`.
- Time is UTC: `2026-11-02T09:30:00Z`.
- A field that ends with `_i18n` holds one text for each language: `{ "cs": "Trička", "sk": "Tričká" }`.

## Read a long list

A list answers with one page and `next_cursor`. Send it back as `cursor` to get the next page. Leave `cursor` out for the first one. On the last page `next_cursor` is missing or `null`.

```bash
cursor=""
while :; do
  page=$(curl -s "$API/admin/v1/orders?limit=100${cursor:+&cursor=$cursor}" \
    -H "Authorization: Bearer $KEY")
  echo "$page" | jq -r '.items[].number'
  cursor=$(echo "$page" | jq -r '.next_cursor // empty')
  [ -n "$cursor" ] || break
done
```

A list that has no `cursor` in the reference answers with everything at once.

## Repeat a request safely

The network can fail after the platform did the work but before you got the answer. Send an `Idempotency-Key` with a request that creates something. If you repeat the request with the same key and body, you get the first answer again and nothing is created twice.

```bash
curl -i "$API/admin/v1/redirects" \
  -H "Authorization: Bearer $KEY" \
  -H "Idempotency-Key: redirect-stare-tricko" \
  -H "Content-Type: application/json" \
  -d '{ "from_path": "/stare-tricko", "to_path": "/p/lnene-tricko" }'
```

Run it twice. The second answer has the header `idempotent-replayed: true`.

- Use a value that belongs to the thing you create, such as the number of the order in your system. A random one is fine if you store it before you send.
- 1 to 255 characters without spaces. The platform keeps it for {{requests.repeatHours}} hours.
- The same key with a different body gets `409 idempotency_conflict`.
- A request that was refused did nothing, so you can use its key again.

The reference lists the header at each request that takes it. Creating an order needs it.

## PUT replaces everything

A `PUT` replaces the whole document. Read it first, change what you need, and send all of it back. A field you leave out is emptied, and a variant you leave out of a product is deleted.

## Limits

| What | Limit |
|---|---|
| Requests of one key | {{keys.perSecond}} a second, up to {{keys.burst}} at once after a pause |
| Body of a request | {{requests.body}} |
| Keys of one shop | {{keys.active}} |
| Webhooks of one shop | {{webhooks.subscriptions}} |

Over the limit you get `429 rate_limited` with the header `Retry-After`. Wait that many seconds.

If you ask for the same thing again and again to see whether it changed, use a [webhook](/webhooks/) instead.
