# Decision record: consent contract (WP9, spec A20)

What themes (the default theme's banner, WP8) and the checkout app may rely on when they ask
for, show or change consent. The server is the only authority: anything that depends on
consent (forwarding events, marketing mail, personalization) resolves it from
`consent_records` at execution time (`commerce::consent::current`). Purposes that a client puts
into a beacon or any other payload are never trusted.

## Purposes

`analytics`, `ads`, `personalization`, `email_marketing`, `review_invites` (A20). The banner
asks for the ones in `GET /shop` → `consent.purposes` (M1: `analytics`, `ads`,
`personalization`); the email purposes belong to checkout placement and the account origin
(`/account/consent`, through `/_p/account/consent`, SHOP-95).

## Recording a choice: `POST /_p/consent`

On the shop origin (`<shop>/_p/consent`) and the checkout origin (`checkout.<shop>/_p/consent`).
The platform banner (`@platform/storefront-sdk/consent-banner`, `saveConsent`) sends it as a
beacon; themes should use that component rather than post themselves. Any theme script can call
it, so it records the browser's cookie categories only and never a customer's preferences
(`same-origin-checkout.md` C9).

```http
POST /_p/consent
Content-Type: application/json
Origin: https://<same origin>

{"purposes": {"analytics": true, "ads": false, "personalization": true},
 "text_version": "2026-09-25"}
```

- `purposes`: any subset of `analytics`, `ads` and `personalization`; the banner sends every
  purpose it offered, granted or refused. Omitted purposes are left as they are. At least one.
  `email_marketing`, `review_invites` and unknown keys are refused (`422`).
- `text_version`: the one from `GET /shop` → `consent.text_version` (the wording the person
  saw), `[A-Za-z0-9_-]{1,32}`.
- Other keys are ignored, `source` included: the server records every choice made here as
  `browser`, because a theme can call the route from any page.
- Same-origin JSON only (`Origin` equal to the page's origin, else `Sec-Fetch-Site:
  same-origin`), 16 kB max. Anything else is `403`/`415`/`413` from the edge.
- Response `200` with the anonymous subject's current state (`ConsentState`):
  `{"purposes": {"analytics": true, "ads": false, "personalization": true,
  "email_marketing": null, "review_invites": null}, "text_version": "2026-09-25"}`.
  `null` = never asked. The email purposes are always `null` here.

Each purpose becomes one append-only `consent_records` row (`subject`, `purpose`, `granted`,
`text_version`, `source`, IP hashed with the daily rotating salt, time), for the anonymous
subject only. The route reads no session or account cookie, and no route on the shop or
checkout origin records a choice for a customer. Email purposes recorded for an anonymous subject
before C9 stay as evidence and are never shown or used.

## Cookies (only after a choice)

Before the first choice nothing is stored on the device (A20).

| Cookie | Value | Attributes | Readable by scripts | Written by |
|---|---|---|---|---|
| `__Secure-consent_id` | anonymous subject id, 32 hex | `Domain=<shop host>; Path=/; Secure; SameSite=Lax; HttpOnly; Max-Age=13 months` | no | edge, on the first `POST` |
| `consent` | granted purposes, comma-separated, URL-encoded (`analytics%2Cpersonalization`; empty = decided, nothing granted) | `Domain=<shop host>; Path=/; Secure; SameSite=Lax; Max-Age=180 days` | yes | the SDK at once on the shop origin, and the edge after every recorded `POST` (same name, domain and path, so it is one cookie) |
| `__Secure-consent_exp` | `1` while the subject's analytics grant covers experiments (the API's `X-Consent-Experiments` answer) | `Domain=<shop host>; Path=/; Secure; SameSite=Lax; HttpOnly; Max-Age=13 months`, cleared (`Max-Age=0`) by a choice that does not cover them | no | edge, after every recorded `POST` |

`Domain=<shop host>` makes both visible on `checkout.<shop host>` (the preferences page runs
there), and lets the preferences page update the banner's cookie. The account origin is
another site and never receives them.

A theme uses the `consent` cookie (`readConsent`, `hasConsent`) only to decide what to render
(banner shown while it is missing; RUM only with `analytics`; recently viewed only with
`personalization`). It is a UI hint, not an authorization.

## Reading the state: `GET /_p/consent`

Same routes, no body. Answers a `ConsentState`: this browser's anonymous subject's cookie
categories; `text_version: null` when there is no choice yet.
Sets no cookies. Themes normally read the `consent` cookie instead (no request).

## Preferences page

`checkout.<shop>/consent` (`GET /shop` → `consent.preferences_url`), linked from the banner
and the footer. It posts the same contract and shows the cookie purposes only.

## Customers

A customer's `email_marketing` and `review_invites` change only on platform pages: the account
origin (`GET`/`POST /_p/account/consent`, source `account`), checkout placement (source
`checkout`) and the newsletter flows (double opt-in, preferences, unsubscribe). Neither sign-in
nor checkout identify copies the anonymous subject's choices to the customer, and nothing links
an anonymous subject to a customer (SHOP-95: the account origin has no consent cookie). Records
written as `source: linked` before SHOP-95, and as `banner` or `preferences` before C9, stay as
evidence.

## Experiments (SHOP-96)

The `analytics` purpose also covers testing page variants to improve the shop: the banner hint
(`consent.analytics_hint`) and the cookie policy templates say so from text version
`2026-10-16` (`consent::TEXT_VERSION`). Every path that grants analytics shows it first: the
banner's first layer (`consent.text`, above "Accept all"), the banner's settings (each offered
purpose's `consent.<purpose>_hint` under its checkbox, as its accessible description) and the
preferences page.

- Only an analytics grant whose text version is a date on or after `2026-10-16`
  (`consent::covers_experiments`) enrols a visitor in an A/B experiment. Non-dated versions
  (`1`, `imported`) never do.
- Older grants keep analytics. They are not enrolled and not re-prompted (the banner shows only
  while the `consent` cookie is missing); they enrol on their next choice. The edge asks the API
  only while `__Secure-consent_exp=1` is set, so an older grant costs no call; the API still
  decides on every call.
- Withdrawal stops enrolment at once: the latest analytics record decides at every request.
  Existing assignments stay until retention (13 months) but nothing new is written.
- An assignment stores the analytics pseudonym (`analytics::anon_id`), the arm and a time;
  never the cookie value, an IP or a user agent.

## Heureka's review questionnaire (SHOP-286)

Neither a consent purpose nor a cookie category. Heureka's terms put it on the shop's legitimate
interest with a refusal before every order (general terms 8.4.2 and 8.8.9), so silence means yes
and the answer belongs to one order. Every purpose above is the opposite: silence means no, and the
latest record speaks for the person.

- `heureka_orders` keeps the answer with the order (`refused`, or the state of the sending). It writes
  no `consent_records` row: a refusal is not a withdrawal of the newsletter or of `review_invites`.
- The other way round it does count: the order is not sent when the latest `email_marketing` or
  `review_invites` record of anyone below is a refusal, or the address is suppressed (terms 8.4.3).
  A missing record is no objection. This is resolved right before the call.
- The buyer is the address of the order, the account that placed it and the account with that address.
  The last one counts only once its address is verified, as when guest orders and newsletter
  subscribers join an account. Each is looked at on its own: a refusal of any of them stops the sending
  until it is taken back there, because the address and the account can belong to two people.
- The checkout sends `heureka_refused` only when the choice was on the screen as the buyer pressed the
  button. Without it nothing is sent.
- Nothing here tells Heureka about an objection. Its terms (8.4.3, 8.8.17) ask the merchant to do
  that; the settings page says so.
