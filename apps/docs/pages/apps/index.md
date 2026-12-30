---
title: Publish an app
description: Register an app, install it in your own shop, and send it to the catalog.
---

An app connects many shops to your service. A shop installs it from a catalog, and your server gets an API key for that shop. If you connect one shop only, you do not need an app: [create a key](/api/) instead.

Your app runs on your server. None of its code runs on the platform or in a shop.

At the end of this page the sample app **Order notes** is installed in your shop and writes a line for every new order.

## 1. Start the sample

Save this as `server.mjs` on a server that the internet can reach over `https`. It needs Node 24.2 or later and nothing else. It keeps the shops and their keys in a file `shops.json` beside it. A real app uses a database and encrypts the keys.

{{file ../../../examples/app-order-notes/server.mjs}}

The sample speaks plain `http` on port 8070. Put a web server with a certificate in front of it that forwards both addresses. With [Caddy](https://caddyserver.com/) this is the whole configuration, and Caddy gets the certificate itself:

```text title="Caddyfile"
YOUR_SERVER {
	reverse_proxy /install localhost:8070
	reverse_proxy /webhooks localhost:8070
}
```

## 2. Register the app

In the admin of your shop go to **Settings → Integrations → Developers** and click **Register an app**. Fill in the form. For the sample these matter:

- The install address is `https://YOUR_SERVER/install`.
- The webhook address is `https://YOUR_SERVER/webhooks`.
- At **Orders** choose **Can read**.
- Choose the event **New order**.

After you save, the admin shows the client id and two secrets. You see the secrets only once:

| Secret | Your server uses it to |
|---|---|
| Client secret, `ecs_...` | exchange a code for the key of a shop |
| Signing secret, `whsec_...` | check that a webhook came from the platform |

Start the sample with them:

```bash
API_URL=https://api.example.com CLIENT_ID=... CLIENT_SECRET=ecs_... \
  SIGNING_SECRET=whsec_... node server.mjs
```

## 3. Install it in your shop

Click **See the app as a shop sees it**, then **Install**. The page says in plain words what the app may do. After you agree, the browser goes to your server, and the sample answers **Order notes is connected**.

Place an order in the shop. The sample prints its number and total.

## 4. Send it for approval

Until now only your own shop sees the app. When it works, click **Send for approval**. The platform looks at it and either puts it into the catalog or sends it back with a reason. You find the answer on the page of the app.

## Next

- [Installing, keys and webhooks](/apps/install/): what your server has to do.
