---
title: Events
description: Every event a shop sends and the data it carries.
---

{{events}}

## The body

```json
{
  "id": "evt_4821",
  "type": "order.paid",
  "created_at": "2026-11-02T09:31:12.408Z",
  "shop_id": "0199f3a2-7c1e-7d40-9b5a-3f2e8c6d1a60",
  "data": {
    "order_id": "0199f3a2-7c1e-7d40-9b5a-3f2e8c6d1a70",
    "number": "20260042",
    "total_minor": 129000,
    "currency": "CZK"
  }
}
```

The data is short on purpose: it says what changed. Ask the API for the rest, for example [the order](/reference/orders/). You then have the newest state, even when the event is late. Names, addresses, emails and phone numbers are never in a webhook. This is personal data all the same: {{personal}}.

`shop_id` says which shop sent the event. A webhook of an [app](/apps/install/#webhooks-of-an-app) also has `installation_id`.

## The data of each event

**Orders**: `order_id`, `number`, and these:

| Event | Also |
|---|---|
| `order.created`, `order.paid`, `order.cancelled` | `total_minor`, `currency` |
| `order.shipped` | `shipment_id`, `carrier`, `tracking_number` (`null` when there is none) |
| `order.refunded` | `total_minor`, `currency`, `refunded_minor`, `full` |

`refunded_minor` is the sum of the refunds so far, not the last one. It counts refunds that went through, of the payment that the order keeps. It leaves out a refund that is still pending or failed, and money sent back because it came twice or too late. `full` says whether the whole payment went back. For each refund read the order.

**Products**: `product_id`.

**Customers**: `customer_id`.

**Stock**: `inventory.changed` has `variant_id`, `product_id`, `kind`, `before` and `after`. When pieces moved, it also has `quantity`, `ref_type` and `ref_id`:

```json
{
  "variant_id": "0199f3a2-7c1e-7d40-9b5a-3f2e8c6d1a70",
  "product_id": "0199f3a2-7c1e-7d40-9b5a-3f2e8c6d1a71",
  "kind": "adjust",
  "quantity": -1,
  "ref_type": "manual",
  "ref_id": "0199f3a2-7c1e-7d40-9b5a-3f2e8c6d1a72",
  "before": { "on_hand": 24, "reserved": 2, "available": 22 },
  "after": { "on_hand": 23, "reserved": 2, "available": 21 }
}
```

`kind` is `settings` when somebody changed whether the stock is counted, or whether it may be sold below zero. `before` and `after` then hold `track`, `allow_backorder` and `available`.
