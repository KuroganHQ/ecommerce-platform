---
title: Errors
description: The shape of an error and what each common code means.
---

An error has a status of 400 or more and a JSON body:

```json
{
  "type": "about:blank",
  "title": "Forbidden",
  "status": 403,
  "code": "missing_scope"
}
```

- Decide by `code`. It does not change.
- `title` and `detail` are for people and may change. `detail` is there when there is more to say.
- `field` is there when one field is to blame.

## Codes of every request

{{errors}}

A request can have codes of its own, such as `sku_taken`. The reference names them at the request.

## What to repeat

| Status | Repeat? |
|---|---|
| 429 | Yes, after `Retry-After` seconds. |
| 500, 503, no answer | Yes, after a pause that grows. Send the same [`Idempotency-Key`](/api/requests/#repeat-a-request-safely) if you create something. |
| 409 `idempotency_in_progress` | Yes, after a second. |
| any other | No. The same request gets the same answer. |
