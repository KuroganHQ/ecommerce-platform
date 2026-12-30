---
title: Paging, repeating, limits
description: How to read long lists, repeat a request safely, and stay within the limits.
---

## Money, time and text

- Money is a whole number of the smallest unit: `129000` with `CZK` is 1 290 Kč. The field is called `amount_minor` or ends with `_minor`.
- Time is UTC: `2026-11-02T09:30:00Z`. A filter that takes a day, such as `placed_from`, means the day in Czech and Slovak time.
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

A list that has no `cursor` in the reference has one page. It holds everything, with three exceptions:

| List | Holds |
|---|---|
| `GET /admin/v1/orders/pickup-points` | the first {{lists.points}} points. `total` says how many there are: search for something narrower |
| `GET /admin/v1/collections` | the newest {{lists.collections}} |
| `GET /admin/v1/themes/revisions` | the newest {{lists.versions}} |

## Repeat a request safely

The network can fail after the platform did the work but before you got the answer. These requests take an `Idempotency-Key`. If you send one again with the same key and body, you get the first answer and nothing is done twice.

{{repeatable}}

The key belongs to the thing you create, not to the attempt. This sample needs an API key with `content:write`:

```bash
curl -i "$API/admin/v1/redirects" \
  -H "Authorization: Bearer $KEY" \
  -H "Idempotency-Key: redirect-stare-tricko" \
  -H "Content-Type: application/json" \
  -d '{ "from_path": "/stare-tricko", "to_path": "/p/lnene-tricko" }'
```

Run it twice. The second answer has the header `idempotent-replayed: true`.

- Use a value from your system, such as the number of the order there. A random one is fine if you store it before you send.
- 1 to 255 plain letters, digits and signs, without spaces. The platform remembers it for at least {{requests.repeatHours}} hours.
- The same key with a different body gets `409 idempotency_conflict`.
- A request that was refused did nothing, so you can use its key again.
- Creating an order needs the header. Elsewhere you can leave it out.

Every other request ignores the header. After a lost answer to one of those, read first whether it was done.

## PUT replaces a document

A `PUT` takes the whole document. Read it first, then build the body from the fields that the reference lists for the request, with your changes in it. What you leave out is emptied, and a variant you leave out of a product is deleted.

Do not send the answer of `GET` back as it is. It has fields such as `id` and `created_at`, and a field that the request does not know gets `422 invalid_body`. The reference names them at each `PUT`.

`PUT /admin/v1/price-lists/{id}/prices` is different. It changes the prices of the variants you send and leaves the others alone.

Some documents have parts that a `PUT` does not touch, such as the parent of a category. The reference says so at the request.

## Limits

| What | At most | Over it |
|---|---|---|
| Requests of one key | {{keys.perSecond}} a second, up to {{keys.burst}} at once after a pause | `429 rate_limited`. Wait as many seconds as the header `Retry-After` says |
| Body of a request | see below | `413 payload_too_large`. Waiting does not help: send less |
| Keys of one shop | {{keys.active}} | The admin refuses a new one |
| Webhooks of one shop | {{webhooks.subscriptions}} | The admin refuses a new one |

{{bodies}}

A picture does not go through the API. You announce it with `POST /admin/v1/assets/uploads` and send the file to the address in the answer. It can have at most {{requests.picture}}. A larger one gets `422 file_too_large`.

If you ask for the same thing again and again to see whether it changed, use a [webhook](/webhooks/) instead.
