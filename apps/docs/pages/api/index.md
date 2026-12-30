---
title: First request
description: Create a key and read the orders of a shop, in ten minutes.
---

At the end of this page your terminal shows the latest orders of a shop.

## 1. Create a key

1. Open the admin and go to **Settings → Integrations → Developers**.
2. Click **New key**. Name it after your program, for example `Warehouse`.
3. At **Orders** choose **Can read**. Leave the rest at **No access**.
4. Click **Create the key** and copy it. The admin shows it only once.

If the admin asks you to log in again, do so: creating a key needs a login that is at most 15 minutes old.

## 2. Tell your terminal

The same page of the admin shows the **Address of the API**. Take the part before `/admin/v1`.

```bash
export API="https://api.example.com"
export KEY="ecp_..."
```

Every sample in these docs uses these two variables.

## 3. Read the orders

```bash
curl "$API/admin/v1/orders?limit=5" \
  -H "Authorization: Bearer $KEY"
```

The answer has the newest orders first. `total` counts all of them and comes with the first page only:

```json
{
  "items": [
    {
      "id": "0199f3a2-7c1e-7d40-9b5a-3f2e8c6d1a70",
      "number": "20260042",
      "placed_at": "2026-11-02T09:30:00Z",
      "email": "jana@example.com",
      "status": "confirmed",
      "payment_status": "paid",
      "total": { "amount_minor": 129000, "currency": "CZK", "formatted": "1 290,00 Kč" }
    }
  ],
  "next_cursor": "0199f3a2-7c1e-7d40-9b5a-3f2e8c6d1a70",
  "total": 42
}
```

This sample is shortened. [The reference](/reference/orders/) has every field.

## 4. Read one order

Take an `id` from the answer:

```bash
curl "$API/admin/v1/orders/ORDER_ID" \
  -H "Authorization: Bearer $KEY"
```

## If it does not work

| You see | Do |
|---|---|
| `401 invalid_api_key` | Copy the whole key. It starts with `ecp_` and is 68 characters long. |
| `403 missing_scope` | The key may not read orders. Create a new one: the scopes of a key cannot change. |
| an empty `items` | The shop has no orders yet. |

## Next

- [Keys and scopes](/api/keys/): what a key can open and how to look after it.
- [Paging, repeating, limits](/api/requests/): read more than one page, and write without doing it twice.
- [Receive a webhook](/webhooks/): hear about a new order instead of asking.
