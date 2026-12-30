---
title: Receive a webhook
description: Start a receiver, add it to a shop and see the first event arrive, in ten minutes.
---

A webhook is a request that the shop sends to you when something happens. At the end of this page your program prints a line each time somebody saves a product.

## 1. Start a receiver

Save this as `receiver.ts`. It needs Node 24 and nothing else. There is also one [in PHP and in Python](/webhooks/signature/).

{{file webhooks/receiver.ts}}

You do not have the secret yet. Start it with any text for now:

```bash
WEBHOOK_SECRET=later node receiver.ts
```

## 2. Give it a public address

The shop must reach the receiver from the internet, over `https`. An address in your own network is refused. Put the receiver on a server, or use a tunnel to your computer.

## 3. Add the webhook to the shop

1. In the admin go to **Settings → Integrations → Webhooks** and click **New webhook**.
2. Enter the address of the receiver.
3. Choose the event `product.updated` and save.
4. Copy the signing secret. The admin shows it only once.

Start the receiver again with the real secret:

```bash
WEBHOOK_SECRET=whsec_... node receiver.ts
```

## 4. Make something happen

Open a product in the admin and save it. The receiver prints the id of the delivery, the name of the event and its data:

```text
0199f3a2-7c1e-7d40-9b5a-3f2e8c6d1a70 product.updated { product_id: '0199f3a2-…' }
```

If nothing arrives, look at **Settings → Integrations → Webhooks → Delivery log**. For each delivery it shows how many times the shop tried and what your server answered last. **Send again** is there too.

## What your receiver has to do

- **Check the signature** before you read the body. Anybody can send a request to your address.
- **Answer with 2xx within {{webhooks.timeout}} seconds.** Put long work into a queue and answer first.
- **Expect the same event twice.** Remember the `X-Webhook-Id` of what you have handled and skip it. **Send again** uses the same id.
- **Do not rely on the order.** A repeated delivery can arrive after a newer one.

## If your server is down

Any answer other than 2xx counts as a failure, a redirect too, and so does no answer. The shop tries again after {{webhooks.firstRetry}} seconds, then waits twice as long each time, at most {{webhooks.longestRetryHours}} hours. After {{webhooks.windowHours}} hours it stops. The delivery stays in the log until somebody deletes the webhook, and a person can send it again.

## Next

- [Check the signature](/webhooks/signature/)
- [Events and their data](/webhooks/events/)
