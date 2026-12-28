# Checkout conversion (SHOP-261)

What proven shops do in their checkout, what ours did, and what we decided. Screens come from Mobbin
(2026-12-26); patterns only, no brand assets or texts were taken.

## Comparison

| Pattern | Seen in | We had | Decision |
|---|---|---|---|
| Discount code folded behind a quiet link in the summary | [GetYourGuide](https://mobbin.com/screens/e0025b2a-5d6b-41c5-bc9c-96c575336ccf), [Webflow](https://mobbin.com/screens/cd26a0ee-ed16-4cca-a50e-e33d95487e6f), [Urban Outfitters](https://mobbin.com/screens/97a77c55-a4e7-42f4-ba9d-5861c2a7b8e7) | No field; codes only through the cart API | Built: "Mám zľavový kód" in the summary. An always open field ([Shop](https://mobbin.com/screens/f07068b4-4c56-4627-a618-98bf0cb7add0)) draws the eye of people without a code |
| Applied code shown as a removable item, discount as its own row | [Polarsteps](https://mobbin.com/screens/cd396aec-83e9-4547-9574-9d36dd339de5), [Dollar Shave Club](https://mobbin.com/screens/9dcb76c7-db3f-45cb-92b6-f3bcde80387e) | The discount row only | Built |
| The refusal stands at the field and says what is wrong | [Zalando](https://mobbin.com/screens/a4a97dd3-c27b-488c-b4a8-d44205bcc8a2), [Bolt Food](https://mobbin.com/screens/7474f025-2fe2-4dee-bafa-7a501457298c) | One general sentence at the order button | Built, one sentence per reason |
| Dates, not a number of days, on each delivery option | [H&M](https://mobbin.com/screens/ade93b48-ded4-461e-b841-ddc72fd3d83a), [adidas](https://mobbin.com/screens/22e66ba4-2f4f-4825-82ab-91fdc1bbc7ea) | Name and price | Built, only from days the shop entered |
| Total and items folded at the top of the phone screen | [SKIMS](https://mobbin.com/screens/24a6f922-8166-4a23-b1fd-60f0bd5853a9) | The summary at the very end | Built as a bar that sticks to the top |
| Total and order button fixed to the bottom | [Vestiaire Collective](https://mobbin.com/screens/82d2b9ac-4293-43c0-b9bc-e84f5b60180d), [UNIQLO](https://mobbin.com/screens/0d6e610c-a281-4e6c-8ad8-dd8ac20bb70f) | Nothing fixed | Not taken: it would sit over the keyboard and the consent, and offer the binding order button before the consent |
| Delivery cost left open until a method is chosen | [Canva](https://mobbin.com/screens/be8f3e8a-0d88-4800-ab77-7301d83d13c5) | "0 €", which read as free | Fixed: "not chosen yet" |
| Countdown and "likely to sell out" | [Tripadvisor](https://mobbin.com/screens/e2878b9d-4236-4054-ae37-1395e3f3e364) | None | Never: fake urgency |

## Discount code

- `PUT /checkout/coupon` runs the cart's own coupon functions behind the checkout capability. The
  answer is the whole recomputed checkout, so no price is worked out in the browser.
- A code the shop does not advertise (`published` off) that does not apply gets the same answer as
  a code that does not exist. Its holder is told to check the spelling and the terms. The cart
  endpoint shares the rule, else it would be the way around it.
- Entered codes are limited to 10 a minute per shop and client IP, cart and checkout together. The
  general storefront limit (20 a second) alone would allow 1.7 million guesses a day.
- A typed code that was never applied stops the order with a sentence until it is applied or
  cleared, so nobody pays the full price by mistake. A refused code stops nothing.

## Expected delivery

- Two optional numbers on a shipping method: working days from the order to the handover, packing
  included. One range instead of separate dispatch and carrier times, because the customer sees one.
- The server counts from the day the order leaves the shop, in Czech and Slovak time: the shop's
  dispatch weekdays, cut-off hour and closing days (`crates/commerce/src/dispatch.rs`). Without that
  setting it counts from the order day, or from Monday for a weekend. Dates are absent when no days
  are entered or when an item is not on hand.
- **A closing day is never a working day**, neither for the packing nor for the way to the customer,
  because one range covers both. Public holidays are ordinary closing days: the admin adds a year of
  Czech or Slovak ones (`apps/admin/src/lib/dispatch.ts`) and the shop may delete any of them.
- **A page with a date expires at the cut-off hour and at midnight.** Its model says so in
  `cache.valid_until`, and the edge does not serve it past that moment, not even as stale.

## Small gaps fixed

- Pressing the order button with an empty or wrong field moves focus to the first such field.
- An empty required address field says what to fill in, at the field.
- Digit keypad for the postcode and company numbers, only where every country in question uses digits.

## Left out, with the reason

| Gap | Reason |
|---|---|
| Wallet buttons above the form ([Dollar Shave Club](https://mobbin.com/screens/9dcb76c7-db3f-45cb-92b6-f3bcde80387e)) | Needs provider contracts, and the consent would have to come before them |
| Product pictures in the summary | Adds image weight to every checkout; worth a measured test of its own |
| Delivery address before the billing address | Changes the VAT and company flow, not a small change |
| Hiding the optional company field | A parcel sent to an office needs the company name even when a person buys |
| Address suggestions while typing | A third party would see addresses; needs a provider and a privacy decision |
| Missing amount for a code with a minimum | The error answer carries no values (`docs/follow-ups.md`) |
