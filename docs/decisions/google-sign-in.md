# Decision record: customers sign in with Google (SHOP-289)

A customer may sign in to their account at a shop with Google. Google says who is there; it never
decides whose account that is. Only a mailbox the customer proved to us does.

## Shape

- **One client for the platform.** `GOOGLE_CLIENT_ID` and `GOOGLE_CLIENT_SECRET` turn it on,
  `GOOGLE_RETURN_URL` is the one address registered at Google:
  `https://<api>/sign-in/google/return`. A merchant can switch it off for their shop.
- **OpenID Connect, authorization code flow** with PKCE (S256), `state` and `nonce`. The API swaps
  the code and checks the ID token with `jsonwebtoken` and Google's published keys. The scope is
  `openid email`. No token of Google is stored.
- **An attempt** (`customer_google_attempts`) is a row for one shop, market, account origin and
  browser, good for 10 minutes. The browser half is `__Host-Http-google`, a host-only cookie on the
  account origin, good for 30 minutes from the last start. A browser that starts again keeps it, so
  an e-mail from its earlier attempt still connects; a value this account origin did not give out
  in the last 30 minutes is replaced. Each attempt has its own `state` and code, and both work once.
- **What an attempt keeps.** Google's number and address of the person only until the attempt is
  finished. Erasing a person deletes the attempts and e-mail links that carry their address or the
  number connected to them.
- **Two steps back.** Google returns the browser to the API, which uses up the `state`, asks Google
  who it is and sends the browser to `/google/return` on the account origin stored with the
  attempt, with a code that works once within a minute. Only the account origin sets the session
  (A1 of [same-origin-checkout.md](same-origin-checkout.md)), and it answers with a redirect to a
  clean address.
- **Who it is.** `customer_identities` keys a customer by `(shop, issuer, sub)`. An address is never
  looked up. An unknown `sub` gets the usual sign-in e-mail at the address Google verified. Opened in
  the same browser it connects the two; opened anywhere else it only signs in, and so it does when
  the merchant or the platform has switched Google off since.
- **No fresh proof.** A session from Google does not count as a proof of the mailbox: setting a
  password without the current one still needs the e-mail link. It also does not collect guest
  orders placed since the last e-mail link.
- **One Google account per customer.** A newly confirmed one replaces the old and signs out every
  other session of the customer, so whoever holds the mailbox now ends the access of whoever held it
  before. A first connection signs nobody out. A `sub` that already opens one customer is never
  moved to another.
- **Removing it** in the account signs out the customer's other devices, as a password change does. Confirmation e-mails
  sent before still sign in, but connect nothing any more.
- **A refusal or an error** comes back with a code too, one that names nobody. So the browser goes on where
  this very attempt was started, also with a second one open.

## Threats

| Threat | What stops it | Shown by |
|---|---|---|
| The address at Google equals somebody's account | Address never looked up; the e-mail link must be opened by the mailbox and in the browser that asked; same answer for a known and an unknown address | `the_address_of_an_account_opens_nothing_until_its_mailbox_agrees`, `a_confirmation_opened_elsewhere_signs_in_and_connects_nothing` |
| An unverified address | No e-mail is sent, back to the sign-in page | `an_unverified_address_at_google_gets_no_mail` |
| `state` or Google's code stolen, repeated, expired or swapped | `state` stored as a hash, used once, 10 minutes; PKCE and `nonce` tie the code to its attempt | `a_state_works_once_in_time_and_only_with_its_own_code` |
| Our one-use code stolen, repeated or expired | Stored as a hash, used once, 60 seconds, only with the browser's cookie | `the_code_of_the_platform_works_once_in_the_browser_and_shop_it_is_for` |
| A second shop or a second browser | Row-level security per shop; market, account origin and browser must match; connections are per shop | the same, `a_connection_means_nothing_at_another_shop` |
| The old Google account after a new one was confirmed | The connection is replaced and every other session deleted in the same transaction | `a_new_google_account_with_the_address_replaces_the_old_one` |
| Two attempts of one browser mixed up, or a mark of the browser made up | The code names its attempt and is used once; only marks we gave out are kept | `asking_google_again_spoils_no_attempt_of_the_same_browser` |
| Google's number left behind after an erasure | Cleared when the attempt finishes; attempts and links with it are deleted | `the_export_names_the_connection_and_erasure_removes_it` |
| Open redirect | The return origin comes from the attempt's row; the path after sign-in is relative and checked in the API and the edge | `nobody_is_sent_to_a_foreign_address`, edge: `everything else ends on the sign-in page…` |
| A login forced on a victim by a link | Starting needs a same-origin request; finishing needs the cookie that start set | `the_code_of_the_platform_works_once…`, edge: `only the account pages start it…` |
| An answer from a wrong issuer or audience, a forged token | `iss` of the answer; signature, `iss`, one `aud`, `exp` and `nonce` of the token, RS256 only | `only_a_token_google_signed_for_this_attempt_counts` |
| A key change at Google | An unknown `kid` reloads the keys, at most every 30 seconds | `a_key_change_at_google_needs_nobody` |
| Google slow or down | 5 seconds per request, then the sign-in page with the e-mail link | `a_refusal_or_an_outage_at_google_leads_back_to_the_sign_in_page` |
| Many attempts | 20 starts per IP and shop in 15 minutes; e-mails share the limits of the e-mail link (3 per address, 10 per IP) | `starting_and_mailing_are_limited` |
| The stand-in in production | With `APP_ENV=prod` the API starts only with Google's own issuer and an https return address | `google_is_off_until_its_client_exists_and_production_asks_only_google` |

Someone who takes over a customer's Google account gets into the connected accounts. That is what a
sign-in with Google means; the customer can remove the connection with the e-mail link alone.

## Not taken

- Google's button script and one tap: their JavaScript on the account origin, and every shop's
  address registered at Google.
- Trusting `email_verified` instead of our e-mail: Google itself warns that the address of a non-Gmail
  account may have changed hands since it was verified.
- A new dependency for OpenID Connect: `jsonwebtoken`, already used for staff tokens, checks
  everything the token carries; what is left is two requests.
