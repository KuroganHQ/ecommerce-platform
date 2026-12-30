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
- `field` names the field to blame, where the platform can say which. A few codes about parcels put the number of the parcel there.

## Codes of every request

{{errors}}

A request can have codes of its own, such as `sku_taken`. The reference names them at the request.

## What to repeat

| Status | Repeat? |
|---|---|
| 429 | Yes, after `Retry-After` seconds. |
| 500, 503, no answer | Yes, after a pause that grows. If the request takes an [`Idempotency-Key`](/api/requests/#repeat-a-request-safely), send the same one. If it does not, read first whether it was done. |
| 409 `idempotency_in_progress` | Yes, after a second. |
| another 409 | Not at once. Something is in the way: read the state again and decide. Some pass by themselves, such as `builds_in_progress`. |
| any other | No. Change the request first. |
