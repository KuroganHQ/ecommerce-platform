---
title: Check the signature
description: How a webhook is signed, with a whole receiver in TypeScript, PHP and Python.
---

Every delivery has these headers:

| Header | Holds |
|---|---|
| `X-Signature` | `t=<time>,v1=<signature>` |
| `X-Webhook-Id` | the id of the delivery. It stays the same when the delivery is repeated |
| `X-Webhook-Event` | the name of the event |

## How to check it

1. Take `t` and `v1` out of `X-Signature`.
2. Join `t`, a dot and the body exactly as it arrived: `1700000000.{"a":1}`.
3. Compute the HMAC-SHA256 of that text. The key is the whole secret, with `whsec_`. Write it as hexadecimal.
4. Compare it with `v1` in constant time.
5. Refuse the request if `t` is more than five minutes away from your clock. This stops somebody who recorded an old request.

Use the raw body. If your framework parses the JSON and you write it out again, the signature will not match.

To test your own code: the secret `whsec_test`, the time `1700000000` and the body `{"a":1}` give

```text
38877139021993b830af32feea6e18a8da83eb2f6e49ee50bd9e4cf4ca4d3789
```

## TypeScript

Run it with `WEBHOOK_SECRET=whsec_... node receiver.ts`.

{{file webhooks/receiver.ts}}

## PHP

Run it with `WEBHOOK_SECRET=whsec_... php -S 0.0.0.0:4000 receiver.php`, or put it behind your web server.

{{file webhooks/receiver.php}}

## Python

Run it with `WEBHOOK_SECRET=whsec_... python3 receiver.py`.

{{file webhooks/receiver.py}}

## Change the secret

Go to **Settings → Integrations → Webhooks**, open the webhook and choose **Replace the secret**. The old secret stops working at once. Deliveries that fail in between are repeated.
