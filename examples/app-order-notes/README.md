# Order notes: a sample app

One file, `server.mjs`, with nothing but Node's standard library (24.2 or later). It shows all an app has to do:

| Step | In `server.mjs` |
|---|---|
| A shop agreed, and its browser arrives at the install address with `?code=` | `GET /install` |
| Exchange the code for the API key of that shop (once, within 10 minutes) | `install` |
| Check that a webhook came from the platform and is fresh | `isSigned` |
| React to `order.created`: read the order with the key and write a line | `onEvent` |
| React to `app.uninstalled`: forget the shop and its key, if it is about this installation | `onEvent` |

Every webhook carries `shop_id` and `installation_id`, the ids that the code exchange answered, so one address serves every shop.
Compare both: when a shop uninstalls the app and installs it again, a late `app.uninstalled` still names the installation that
ended, and must not cost the shop its new key.

A webhook that got no 2xx answer comes again with the same `X-Webhook-Id`. The sample uses that: while it does not have the key of a
shop, because the code is not exchanged yet, it answers 503.

## In the local stack

`make up && make seed` starts it and puts it into the catalog: Admin → Apps → Order notes → Install. Place an order in the demo
shop and look at `make logs s=app-order-notes`.

## Your own

1. Admin → Settings → Developers → Register an app. The install address is `https://<your server>/install`, the webhook address
   `https://<your server>/webhooks`. Allow it to read orders and choose the event "New order".
2. Store the client secret and the signing secret on your server.
3. Start it:

   ```bash
   API_URL=https://api.<platform domain> CLIENT_ID=... CLIENT_SECRET=... SIGNING_SECRET=... node server.mjs
   ```

4. Install the app in your own shop, try it, and send it for approval.

The sample keeps the shops and their keys in `shops.json` beside it, or in the file that `SHOPS_FILE` names, readable by its owner
only. A real app uses a database and encrypts the keys: whoever has a key can do everything the shop allowed.
