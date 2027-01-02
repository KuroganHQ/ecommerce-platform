# Runbook

Operations for the local stack and the checklist for going to production. Spec: §3.1 (local vs
prod), §13 (background processing), §15 (operations), §17 (M1 = local pilot acceptance).

## 1. Operations

| Task | Command |
|---|---|
| Start everything (build, wait until healthy) | `make up` |
| Dependencies only (run api/worker natively) | `make dev-infra` |
| Stop (volumes kept) / wipe data | `make down` / `docker compose down -v` |
| Status / logs of one service | `make ps` / `make logs s=api` |
| Migrations | applied by the one-shot `migrate` service on every `make up`; natively `make migrate` |
| Demo shop + published theme/checkout (idempotent) | `make seed` |
| Build + publish theme and checkout artifacts for every tenant | `make theme-build` |
| Superadmin CLI | `make admin args="<command>"` (in the api container) |

**Health.** `GET /healthz` = liveness (process up). `GET /readyz` = database + object storage;
`503` when either is down; `200` with `degraded` when only Meilisearch is down (search is a
degraded component, A27). The edge has `/_edge/healthz` on its internal port 8788.

**Logs.** `tracing` JSON lines on stdout. Every API response carries `x-request-id` (generated
unless the caller sent one); search logs for it. API request logs use route templates, and edge
error logs use safe path labels. For any historical logs retained from before WP25, search for
`/storefront/v1/orders/` and `/storefront/v1/withdrawals/` and purge matching entries; revoke
exposed order/withdrawal capabilities before granting log access. Do not export raw matches.

### Local pilot and verification

From a fresh checkout: `pnpm install && make up && make seed`. The demo has 60 products across
CZ/SK markets; browse `demo.localhost:8080` and use the `owner@lnen.example` magic link in
Mailpit for admin. Ports and local credentials are in `.env` (copied from `.env.example`); use
`make ps`, `make logs s=api`, and `make down` for routine operation. `make seed` publishes the
theme and checkout artifacts, so a separate `make theme-build` is needed only after source edits.

| Layer | Command | Needs |
|---|---|---|
| Rust unit + database integration, TS unit | `make test` | `make dev-infra` or `make up` |
| Search relevance integration | `make test-search` | Meilisearch + Postgres |
| rustfmt, Clippy, Biome, TS typecheck | `make lint` | installed Rust/TS dependencies |
| Full browser acceptance (four workers) | `make e2e` | `make up && make seed`, Playwright Chromium |
| Serial Lighthouse + JS + axe gate | `make perf` | the seeded stack, local HTTPS port |
| Built-image boot/degraded readiness | `scripts/smoke-images.sh` | freshly built images |

Playwright covers keyboard browsing, cart and checkout, including pickup-point and payment
selection, plus an admin product edit. For a manual keyboard pass, start on a product page and
Tab through variant, cart and checkout; verify visible focus, the Packeta dialog's Tab trap and
Escape, legal checkboxes, payment choice, and focus after the admin product save. Record any
visual or interaction defects for the UI owner; automated axe checks cannot prove the full WCAG
2.2 AA target. Local e2e contexts send a signed rate identity so concurrent browsers have
separate buckets. Auth and edge reject `E2E_RATE_SECRET` unless `APP_ENV=dev`; normal traffic
keeps the peer-IP rate limit.

### Verify (local test run, optional for now)

CI (`.github/workflows/ci.yml`) runs on every PR: rustfmt, Clippy, the OpenAPI drift check, Biome,
the TS typecheck, and **the whole Rust suite** against Postgres, stripe-mock and Meilisearch
(`make test-rust`, `make test-search`). Two ignored Rust tests stay out, named in
`.config/nextest.toml`: one asks public hosts on the internet, one is a calibration for release
builds. CI does **not** run vitest, the browser specs with their axe checks, theme builds, the
image smoke test or `make perf`; those run on the developer machine through `pnpm verify`. It is
not required or enforced at the moment: a PR merges once CI and its review are clean. Run it when
a change touches the storefront, admin, themes, images or performance:

```bash
pnpm verify <PR#>          # tests for the areas the PR touches
pnpm verify <PR#> --full   # everything: release, or when in doubt
```

It refuses drafts, unmergeable PRs, PRs behind `main` (`gh pr update-branch <n> --rebase`), and
a local PR branch that differs from the pushed head. It checks out the PR head in a temporary
worktree (your working tree is not touched), maps changed
files to areas via `scripts/verify-areas.txt`, and runs: vitest for changed TS (`--changed`),
`make test-rust` + `make test-search` when Rust, migrations or fixtures change, and the e2e specs
(with their axe checks) linked to each area. Shared code (UI kit, admin shell/i18n/API client,
auth, edge, migrations, API core, compose, e2e support/config), a file no area maps, or
`--full` runs everything: all Rust and TS tests, all e2e, the image smoke test and `make perf`.
The stack is a separate compose project `ecommerce-verify` on ports 18080/18443/15432/…
(caller `COMPOSE_*`, database, port and `E2E_*` variables are unset first), seeded like the old
CI acceptance job (`make seed` + `scripts/seed-m2-perf-review.sh`), and removed with its
containers, volumes and image tags on success, failure or Ctrl-C (a `kill -9` leftover is
removed by the next run); it never touches the dev stack (`ecommerce`).
Committed `.only` fails both runners. One run at a time (lock in
`~/.cache/ecommerce-verify-merge/`; the persistent Cargo target dir lives there too, built
through sccache without incremental and cut to 30 GB by `cargo sweep --maxsize` before each
cargo stage).

On success it posts `local-verify=success` on the PR head, with the verified `main` commit at the
start of its description, and prints the merge command,
`gh pr merge <n> --squash --delete-branch --match-head-commit <sha>`. It never merges itself:
the merge is a separate decision, taken after review. If `main` moved during the run it fails
instead (rerun after updating); if `main` moves after it, update the PR and verify again
before merging. On failure it posts `failure` (`error` if
aborted), does not merge, lists the failing specs with a `make e2e args="…"` line to rerun
them against the dev stack, and keeps each Playwright project's traces and JSON report in
`~/.cache/ecommerce-verify-merge/pr-<n>-test-results/`; stack logs in `pr-<n>-stack.log`.

`.githooks/pre-push` refuses pushes to `main` (enable with `git config core.hooksPath .githooks`;
`pnpm install` does it). CI's `gate` job fails a `main` commit that did not come from a merged PR.
The repository allows squash merges only. Merge with
`gh pr merge <n> --squash --delete-branch --match-head-commit <sha>` so a later push cannot slip in.

When a spec starts visiting a new page, add it to that page's line in `scripts/verify-areas.txt`
(map by the pages a spec visits, not its folder).

**Release:** `pnpm verify <release PR#> --full` is the full acceptance run; optional while local
verification is suspended.
The M3 criterion-to-test map is [`docs/acceptance/m3.md`](acceptance/m3.md).

## 2. Metrics

api and worker serve Prometheus `/metrics` on a separate internal port (api
`METRICS_BIND=0.0.0.0:9100`, worker `0.0.0.0:9101`). The ports are not published and Caddy does
not route them. Scrape locally:

```bash
docker compose exec caddy wget -qO- http://api:9100/metrics
docker compose exec caddy wget -qO- http://worker:9101/metrics
```

| Metric | Type, labels | Meaning |
|---|---|---|
| `http_requests_duration_seconds` | histogram; `method`, `route`, `status` | API latency per route template |
| `jobs_queue_depth` | gauge; `kind`, `status` | jobs per kind and status (`queued`, `running`, `dead`, ...) |
| `jobs_lag_seconds` | gauge; `kind` | age of the oldest due queued job |
| `outbox_lag_seconds` | gauge | age of the oldest undispatched outbox event |
| `job_duration_seconds` | histogram; `kind`, `outcome` | handler run time |

Suggested alerts:

| Alert | Condition |
|---|---|
| Outbox stuck | `outbox_lag_seconds > 60` for 5 min |
| Dead jobs | `increase(jobs_queue_depth{status="dead"}[15m]) > 0` |
| Job backlog | `jobs_lag_seconds > 300` for 5 min |
| 5xx rate | `sum(rate(http_requests_duration_seconds_count{status=~"5.."}[5m])) / sum(rate(http_requests_duration_seconds_count[5m])) > 0.01` |
| Latency | p95 of `http_requests_duration_seconds` > 500 ms for 10 min |

## 3. Dead jobs and sweepers

A job is `dead` when its attempts are exhausted, when the handler returned a permanent error,
or when its lease expired on the final attempt (the worker died mid-run). Dead jobs are kept
30 days, then deleted.

- **Admin:** `/platform/jobs` in the admin, visible only to users in `platform.platform_admins`:
  list, inspect the last error, requeue.
- **CLI:** `make admin args="dead-jobs"` lists them; `make admin args="requeue-job --id <id>"`
  requeues one. Fix the cause first, or it dies again.

Sweepers run in the worker cron every 15 min:

| Sweeper | Action |
|---|---|
| Media stuck in `processing` whose job died | asset → `failed` with a reason (re-upload) |
| Abandoned uploads | `pending` > 24 h → deleted; upload objects removed after completion |
| Carts | open, inactive 30 days, no order → deleted; used/expired checkout handoffs → deleted |
| Search indexes | indexes of locales no longer sold in any market → dropped |

## 4. Search reindex

Full rebuild for all tenants: `make admin args="reindex"`. One tenant: the admin's search page
or `POST /admin/v1/search/rebuild`. The rebuild builds a fresh index and swaps it in, so search
keeps serving the old index meanwhile. While Meilisearch is down or empty, storefront search
answers `503` and `/readyz` reports `degraded`; everything else works.

## 5. Webhooks

| Aspect | Behaviour |
|---|---|
| Signature | `X-Signature: t=<unix>,v1=<hex>`, HMAC-SHA256 with the subscription secret over `<t>.<raw body>`. Receivers verify with a constant-time compare and reject `t` older than 5 min. |
| Retries | exponential backoff for 24 h, then the delivery is `dead`; redeliver from the admin |
| Delivery | at least once: receivers must be idempotent |
| SSRF | the client connects to public IPs only (the resolved addresses are checked). `SAFE_FETCH_ALLOW_HOSTS` is a dev-only allowlist (e.g. the local `mocks` service) and is ignored (with a warning) unless `APP_ENV=dev`. |
| Secrets | stored encrypted (AES-256-GCM) with `SECRETS_KEY` (64 hex characters: `openssl rand -hex 32`). Rotating `SECRETS_KEY` means re-encrypting every secret: not supported yet (manual; see follow-ups). Losing it means every subscription needs a new secret. |

## 5b. API keys (SHOP-299)

| Aspect | Behaviour |
|---|---|
| Address | Third parties call `https://api.<domain>/admin/v1/...`, the same host the admin uses, with `Authorization: Bearer ecp_...`. The proxy in front must answer 404 for `/internal/*` and `/storefront/*` on that host, as `docker/caddy/Caddyfile` does. Browsers on other sites get no CORS header: a key belongs on a server. |
| Who | An owner or admin creates a key under Admin → Settings → Developers with a login under 15 minutes old. At most 20 active keys a shop. |
| Reach | Only routes whose `#[utoipa::path]` names a scope under `api_key`, and only when the handler takes `Caller`. Everything else answers `403 not_for_apps`. `openapi.json` shows the scopes of each route; `crates/api/tests/it/api_keys.rs` lists the routes that stay with staff and fails for a route nobody decided about. |
| Shop | The key decides it. Another `X-Tenant-Id` answers `403 key_of_another_shop`. Keys of a suspended shop do not work. |
| Limits | 10 requests a second with bursts of 50 for each key, then `429 rate_limited` with `Retry-After` (`StorefrontLimiter::api_keys`, in the memory of each API process). Requests with an unknown key are not counted: limit them by address at the proxy if somebody floods the API. |
| Stored | `api_keys` keeps the SHA-256 and the last four characters. A lost key cannot be shown again. Revoked rows stay, because the activity log and the history of orders name the key. |
| A leaked key | Admin → Settings → Developers → Revoke; its next request gets `401 invalid_api_key`. Then look in two places, both name the key: the activity log, filtered by the key, and the history of the orders it could have worked on. Some work on an order (a note, a cancelled label) is only in the history of that order. Reading is not in that log: with `orders` or `customers` treat it as a leak of personal data. |

The site for developers (`apps/docs`, SHOP-301) is static: build `apps/docs/Dockerfile` with the build argument
`DOCS_ORIGIN=https://developers.<domain>` and serve it there. It needs no settings, database or secrets and calls nothing.
`DEVELOPER_DOCS_URL` (build argument `VITE_DEVELOPER_DOCS_URL` of the admin image) is its address for the links in the
admin; empty hides them. `developers` is a reserved slug, so no shop can take the address. The tables of scopes, events, errors,
settings of components, theme rules and limits are read from the code while the site is built; the build stops when a name has no words in
`apps/docs/scripts/tables.ts`.

## 5c. Apps (SHOP-300)

| Aspect | Behaviour |
|---|---|
| What an app is | A service on its developer's server. It works with a shop through an API key and webhooks; none of its code runs here or in a shop. An admin of any shop registers it in Admin → Settings → Developers, and it works in that shop at once. |
| Review | "Send for approval" puts the latest version on `/platform/apps` (superadmins, see 5). Listing it shows it to every shop; sending it back needs a reason. Every later change of a listed app, its texts too, is a new version that has to be approved. Shops keep what they agreed to until an admin there agrees to the new version. |
| Installing | An owner or admin with a login under 15 minutes old agrees to one version. The browser goes to the registered install address with `?code=`. The app sends the code with its client id and client secret to `POST https://api.<domain>/oauth/token` (form fields as in RFC 6749) and gets an API key. A code works once, for 10 minutes, for that app only. |
| Access | One active key for each installation, limited to the agreed scopes, with the limits of 5b. Agreeing again ends the old key. Webhooks are signed with the app's signing secret and carry `shop_id` and `installation_id`; the exchange answers both. When the address or the events of an app change with a consent, its old webhook ends with everything that still waited, so nothing meant for the old address reaches the new one. |
| Personal data | `PERSONAL_DATA` in `crates/commerce/src/webhooks.rs` lists the fields of webhooks that are personal data, and the consent marks those events. `crates/commerce/tests/it/webhook_fields.rs` fails for a new field that nobody decided about. |
| Ending it | Uninstalling revokes the key and removes the webhooks at once. The job `apps.uninstalled` tells the app; it is retried for about a day and then waits among the dead jobs. |
| A bad app | `/platform/apps` → In the catalog → Suspend. Its keys answer `401` and its webhooks stop in every shop with the next request; new installations are refused. "Allow again" undoes it. An app that never left its home shop is not on that page: suspend it with `UPDATE platform.apps SET suspended_at = now(), suspended_reason = '...' WHERE id = '...'`. |
| A leaked secret | The developer replaces it on the app's page. The old one stops at once. |
| Secrets | `SECRETS_KEY` seals the signing secrets. Without it apps cannot be registered (`503`) and webhooks wait. |

The sample app `examples/app-order-notes` runs in the local stack, and `make seed` puts it into the catalog. It exists only
where `SAMPLE_APP_URL` is set; do not set it in production.

## 5d. Plans of the shops (SHOP-307)

Names, prices, limits and the trial stand in `crates/commerce/src/plans.rs` and nowhere else. A shop that signs
up gets a trial of 30 days; one made with `create-tenant` has no plan and no limits. Shops pay to the platform's
own Stripe account, the one of `STRIPE_SECRET_KEY`.

Switching it on, once per Stripe account (test mode first):

1. In Stripe, Developers, Webhooks: an endpoint for `https://<api>/webhooks/stripe/billing` with
   `checkout.session.completed` and every `customer.subscription.*` event. Its secret is
   `STRIPE_BILLING_WEBHOOK_SECRET`, for the API and the worker. Plans are on when this and the Stripe key are set;
   without them no trial ends and nothing is sold.
2. `api admin sync-plans` writes three products, twelve prices and two portal settings (one for each currency).
   Run it again after every change in `plans.rs`; a second run changes nothing. A new price gets the lookup key of the
   old one, and shops that pay the old price keep it and their plan. An unknown parameter means that the API version
   of the Stripe account is too old for `trial_update_behavior`.
3. In Stripe, Settings, Billing, Subscriptions and emails: after the last retry of a failed payment choose **cancel
   the subscription** or **mark it as unpaid**. Left as "past due", a shop keeps its plan without paying.
4. VAT: prices are without it. Set up Stripe Tax, then `BILLING_AUTOMATIC_TAX=1`.

What a shop has comes from Stripe, read again on every event, on the way back from Stripe and by `billing.sweep`
every 30 minutes, so a lost webhook is late, never wrong. Look at `platform.subscriptions` and
`platform.tenants.lapsed_at`. The worker log line `the price of a subscription names no plan` means a price made by
hand in Stripe: give it the metadata `plan` (`launch`, `grow` or `scale`).

A newsletter that no longer fits when its time comes goes back to a draft and says why.

A shop closes 14 days after the trial or the last paid day, by time alone: no job does it and no column says it.
`plans::ensure_open` refuses every new cart, open checkout and order with `409 shop_closed`; the edge gets `closes_at`
with the host and answers visitors with 503 and a page that names the seller (`apps/edge/src/closed-shop.ts` lists
what stays open: orders with their payment and withdrawal, accounts, unsubscribing, legal pages). Newsletters that come
due go back to the drafts, automatic emails are dropped. A payment opens the shop with the next request. Nothing is
deleted.

## 6. Analytics and privacy

- Before consent: only edge counters per route template and day, no identifiers, no cookies.
- Events are stored only when the server resolves an `analytics` consent for the session
  (never trusting a client flag).
- `events` is partitioned by month; retention 13 months (the nightly job drops older
  partitions). Rollups run hourly.
- The dashboard funnel counts consented sessions only, so it undercounts by the non-consent
  share.

### Ad-platform forwarders (WP20)

| Aspect | Behaviour |
|---|---|
| Platforms | Meta Conversions API (Graph v26.0), GA4 Measurement Protocol (EU endpoint), Google Ads via the Data Manager API (`events:ingest`, OAuth refresh token), Seznam SEM server-to-server (`sem.seznam.cz/rtgconv`). Admin → Settings → Ad tracking. |
| Consent | Captured only when the consent records grant `ads` to the visitor's subject; resolved again right before each send (a refusal on the customer account also stops purchases). Recording `ads = false` cancels the subject's waiting deliveries. |
| Data | `ad_deliveries` keeps the pseudonymous subject, order id, SKUs, the page (derived from the catalog, never a client-reported path) and the user agent (cleared when finished); email/phone are read from the order and hashed per vendor at send time. The log has no payloads. Finished deliveries are purged after 90 days. |
| Retries | Queue retries (`adtracking.deliver`, 12 attempts, backoff 5 s doubling to 1 h, about 2.5 h); 408/429/5xx retry, other 4xx fail at once. Dead jobs show in the superadmin jobs view. Per-tenant rate limit per platform in each worker process. |
| Credentials | Sealed with `SECRETS_KEY` (same key as webhooks); without it the admin answers 503 and deliveries wait. |
| Local | `AD_PLATFORMS_BASE_URL=http://mocks:4010/ads` (dev only) sends every vendor call to `apps/mocks`; `GET http://mocks.localhost:<port>/ads/<meta|ga4|google|sklik>/requests` shows what arrived, `PUT .../config {status, fail_times}` injects failures. |

### Heureka's review questionnaire (SHOP-286)

| Aspect | Behaviour |
|---|---|
| Call | `POST https://api.heureka.<cz\|sk>/shop-certification/v2/order/log` with the key and the address in the body, after the placement, by the job `heureka.report`. Admin → Settings → Heureka. |
| Once | Heureka has no idempotency key, so `heureka_orders.status = 'sending'` is committed before the call. No answer, a 5xx, or a worker that died in between ends as `unclear` and is never repeated; staff see it on the order. |
| Key | Sealed with `SECRETS_KEY`; without it the admin answers 503 and orders wait. |
| Local | `HEUREKA_BASE_URL=http://mocks:4010/heureka` (dev only). `GET http://mocks.localhost:<port>/heureka/orders` shows what arrived. The key of 32 zeros is unknown, the key of 32 `f` loses the answer. |

### Google Search Console (SHOP-290)

| Aspect | Behaviour |
|---|---|
| Access | One service account of the platform. Each merchant adds its address as a user with the permission Restricted to their own property (Admin → Analytics → Google searches). Scope `webmasters.readonly` only. Without `SEARCH_CONSOLE_EMAIL` and `SEARCH_CONSOLE_PRIVATE_KEY` the feature does not exist: no menu entry, 404. |
| Whose property | The account can read the properties of many shops, so the server ties a property to a shop when it is connected, at every read and every time the page opens. During a read it looks again before each request and before it stores a day, and an AI proposal looks again before it takes searches: only addresses that are verified at that moment count, also for rows stored earlier. The property must cover a verified domain of the shop, or be exactly the shop's address on the platform. One property belongs to one shop (unique in the database). Google is asked only for pages on the shop's own hosts, and other pages are dropped again before they are stored. |
| Reading | The job `search_console.due` (every 15 minutes) queues `search_console.read` for shops whose `next_read_at` has come, which is once a day. It reads finished days only: up to the day before Google's `first_incomplete_date`, or, when the answer has no such mark, up to the last date in it. Google leaves out days without numbers, so "numbers up to" can stand still for a shop nobody searched for. It reads day by day, at most 50,000 rows a day, 28 days the first time. A stored day is replaced as a whole. `reading_until` keeps a second run away. |
| Failures | A quota refusal waits for `Retry-After`, or 15 minutes, counted from the refusal, and goes on with the next missing day; after four failures in a row, or a refusal a person has to solve, the next try is a day later. Staff see the problem on the page. `platform_key` is yours: the key, the account or the API in the Google project. Google's status and reason are in the worker's log, never a search. |
| Data | `search_console_rows` (day, page, search, impressions, clicks, position). Searches with an `@` or nine digits in a row are never stored. The page shows searches with at least 10 impressions in the last 28 finished days, and only those count for "enough data". Older days are kept only for searches that are not rare in those 28 days; everything goes after 90 days (`maintenance.cleanup`), and all of it on disconnecting. Not in the data export: a copy would outlive that, and the merchant has the original at Google. |
| AI | A proposal stores the address of the page, not the list of searches; the job looks them up and passes them as data. Its texts and warnings can hold words of them, so a proposal nobody approved is deleted on disconnecting, on connecting another property, and once its oldest search is older than 90 days (`ai_proposals.searches_from`), and it is not in the data export. An approved proposal stays, with the texts that were not chosen and its warnings. |
| A leaked key | It reads every connected property until it is revoked: delete the key in Google Cloud (IAM → Service accounts → Keys), create a new one, replace `SEARCH_CONSOLE_PRIVATE_KEY`, restart the API and the worker. Merchants do nothing. |
| Local | `apps/mocks` stands in for Google. `PUT http://mocks.localhost:<port>/google/test/sites/<encoded property>` with `{"rows": [{"page", "query", "clicks", "impressions", "position"}], "days": 90}` lets our account in and sets the numbers of each day; `refuse: {"status", "reason", "retryAfter", "times"}` refuses; `DELETE` takes the access away. |

### The theme's code on GitHub (SHOP-298)

| Aspect | Behaviour |
|---|---|
| Access | One GitHub App of the platform. An admin of a shop lets it into repositories and connects one of them with a branch (Admin → Theme → Code on GitHub). Without the settings `GITHUB_APP_*` the feature does not exist: no card, 404. |
| Whose repository | The way to GitHub carries a random `state`, stored as a hash, good once, for 30 minutes and only for the staff member who started. On return GitHub says to that person's own login which repositories they can push to; only those can be connected. The `installation_id` in the return address is ignored. The person's token is used for this one question and never stored. |
| A push | `POST /webhooks/github` checks `X-Hub-Signature-256` over the raw body, finds the shops with exactly this installation, repository and branch, and queues `themes.github_sync`. The job reads what the branch holds now, so a repeated, late or replayed message changes nothing and of several pushes the newest wins. A commit makes at most one version of a connection. Reading and sending of one shop take turns (a Postgres advisory lock held by the job); a job that finds the turn taken fails with "another job works with this repository" and is tried again seconds later. Nothing is ever published by a push. |
| Files | The archive goes through the reader of uploaded themes with the same limits (20 MB packed, 50 MB and 5,000 files unpacked, files outside a theme included). Files outside a theme are left out and counted. A file inside `src/`, `public/` or `checks/` that breaks a rule refuses the push; the reason is on the page and in the status of the commit. |
| A published version | The connection remembers the version that was published last and is not on GitHub yet (`theme_github_connections.owed`). Publishing sets it, also when somebody goes back to an earlier version; a newer publication replaces it; only the job clears it, once the branch has the commit or a pull request for it is open. The job `themes.github_sync` reads the branch and then settles this, by the real head of the branch: (1) its commit belongs to the owed version: nothing to send; (2) it belongs to a version customers had, or one the owed version was made from: a commit on the branch, on top of it; (3) anything else is a change nobody published, so it stays and a pull request on top of it asks. The same when the branch is protected. A proposal is found again by its branch as long as the files at its tip are still those of the version; once somebody worked on it, it is theirs, and the version gets a new one. The commit has exactly the files of the version; everything outside a theme stays, and `README.md` belongs to the repository: it is never read, written or deleted, except that an empty repository gets one with the first commit. The platform never forces a branch. A change of the look alone makes no version and is not sent. |
| Failures | While three builds run, a push is tried again every minute. A spent limit of GitHub waits as long as GitHub says. No answer: the job's usual retries. If the rules of a branch refuse the first commit, or GitHub refuses a pull request, the page shows GitHub's own words and what to do. The version stays owed, whatever is pushed meanwhile, and "Read now" tries again. `platform_key` on the page is yours: the client secret, the private key or the client id. GitHub's status and message are in the log, never a token. |
| A leaked key | The private key or the client secret: create a new one in the settings of the app, set it, restart the API and the worker, then delete the old one there. The private key reaches every repository the app is in until it is deleted, so delete it first if somebody uses it: until the new one is set, pushes wait and merchants see `platform_key`. The webhook secret: set a new one in the app and in the settings at the same time; whoever has the old one could only make us read a branch again. Merchants do nothing. |
| Local | `apps/mocks` stands in for GitHub with real commits and branches. `POST http://mocks.localhost:<port>/github/test/push/acme-studio/shop-theme` with `{"files": {"src/x.ts": "...", "src/old.ts": null}, "message": "..."}` pushes; `GET .../github/test/repos/acme-studio/shop-theme` shows branches, statuses and pull requests; `DELETE .../github/test` starts over. |

## 6b. Email marketing (WP18)

| Topic | Operations |
|---|---|
| Sending | `marketing.campaign_batch` jobs: 500 recipients per batch, at most 500 marketing messages per tenant and minute (`email_settings` window). A stuck campaign shows as `sending` with a dead batch job in the superadmin job view; retrying the job is safe (one send per campaign and subscriber). |
| Re-checks | Status, `email_marketing` consent (address or linked customer, latest wins) and suppression are checked when a batch runs and again right before SMTP; a withdrawal between the two marks the message `failed` (`not_subscribed` / `no_consent`). Marketing mail with an uncertain SMTP outcome is never resent (A14). |
| Bounces | `POST /webhooks/ses` (HTTP Basic, `MAIL_EVENTS_SECRET`, unset = off; SNS signature, `MAIL_EVENTS_TOPIC_ARNS` allowlist, 1 h freshness and MessageId dedup when the topics are set, which production requires). Permanent bounce: suppressed for every stream, subscriber `bounced`; complaint: suppressed for marketing, subscriber `complained` + consent withdrawal. Only the recipient of the referenced message is ever suppressed. Staff can remove a suppression in Admin → Emails (audited). |
| Links | Unsubscribe/preference/click links carry a per-recipient token (hashed at rest); click targets are HMAC-signed per campaign, so the redirect is never open. |

## 6c. Data import, export and GDPR requests (WP13b)

| Topic | Operations |
|---|---|
| CSV imports | Admin → Data → CSV import. `data.import` jobs (`analyze`, then `apply`); a run stuck in `analyzing`/`applying` has a dead job in the job view, and retrying it is safe (natural-key upserts; `apply` resumes after the last committed batch of 200). Files: 20 MB, 50 000 rows; deleted once applied. Historical orders go to `archived_orders` only and never trigger payments, stock, invoices, mail or events. |
| Subscriber evidence | Rows with `consent_at` + `consent_source` record an `email_marketing` grant at that time (source `import`) and subscribe the address only if it is the latest decision of the address and of a customer account with it, and the address is not suppressed. Rows without evidence stay `pending` (never marketable, never mailed). |
| Exports | `data.export` job writes `exports/<tenant>/<id>.zip` (private bucket): every RLS-forced tenant table as JSONL without `bytea` columns, password hashes, mail bodies or unsubscribe URLs. Download = 5-minute presigned URL, owner/admin with a login under 15 minutes, audited. |
| Access / erasure | Admin → Data → Export and privacy (owner/admin, fresh login, audited). Erasure is refused while an order of the person is unfinished, a withdrawal is open, a refund pending, or an import/export is running. It deletes the account, subscriber, analytics/ad rows; anonymizes orders, addresses, carts, withdrawals, archived orders and the mail log; pseudonymizes consent records; keeps invoices, credit notes and bank transactions. Files (labels, document sheets, all earlier exports, unapplied import CSVs) are removed by a retried `privacy.delete_objects` job. Backups keep the data until they rotate. |

## 6d. AI theme editing (WP24)

| What | How |
|---|---|
| Runs | Admin → Theme → "Change the shop": the conversation, with the state and the reason of every run; "Show the steps and the code" has the tool steps and the diff. DB: `ai_theme_runs` (per tenant, RLS). |
| Stuck run | A run silent for 60 min is failed by the hourly `themes.maintenance` (`interrupted`); a worker restart mid-run does the same on the job retry. The merchant starts a new run. |
| Cost | `ai_usage` rows with `feature = 'theme_edit'` (Admin → Settings → AI). Per-run caps: 25 turns, 4 check runs, 3 M tokens, USD 8, 45 min. |
| Logs | worker `ai turn` (model, stop reason, tokens, cache reads, ms) and `ai theme run finished` (status, turns, checks, tokens, cost); never prompt or file content. |
| Manual smoke with a real key | `.env`: `ANTHROPIC_API_KEY=sk-ant-...`, `make up && make seed`, then in the admin run a few prompts from `docs/decisions/ai-edit-prompts.md` on the demo shop; check `cache_read` > 0 from the second turn on, the diff, the report, accept → preview → publish → rollback. |

Keep `ANTHROPIC_API_KEY` in the secret manager, never in source or browser configuration. Set
`AI_PLAN_QUOTAS` for the shops without a plan (the others have what `plans.rs` says) and review the monthly token and USD-micro cost counters in
Admin → Settings → AI. The theme agent has server-side per-run ceilings (table above); set a
monthly tenant override with `api admin set-ai-quota --tenant <slug> --tokens <n>` when needed.
Test refusals, truncated responses, repair exhaustion and cancellation with a real provider on
a disposable shop before enabling the feature for merchants. A successful fake-provider run
does not measure model quality or production cost.

## 6e. Checkout mode per shop origin (SHOP-54)

Every exact shop origin has a checkout mode (`isolated` by default: checkout on `checkout.<shop>`,
or `same_origin`), a recorded history and a mode generation (`same-origin-checkout.md`, C3 and
Routing). Nothing switches by itself: domain verification and migrations leave every origin isolated.

1. **Readiness.** `SAME_ORIGIN_CHECKOUT_READY=1` on the API is the operator's statement that every
   same-origin setting is provisioned: `EDGE_PAGE_TOKEN_SECRET`, the account origin and its callbacks,
   the active checkout build, Stripe and Packeta for the shop origin. Without it a switch to
   same-origin answers `409 checkout_not_ready`. Leave it unset in production until SHOP-54's
   release gates (slice 18, operator gates) pass.
2. **History** (owner, login under 15 minutes): `POST /admin/v1/checkout-origins/history` with
   `{"origin": "https://shop.example"}` for a platform hostname, which the platform claim of the
   tenant must cover from its first response (hostnames from before SHOP-54 have no complete claim
   and stay `unknown_or_used`). A custom domain needs `"attestation_version": 1`, the merchant's
   acceptance of: "I know the full history of this exact web address. It never served a website
   outside this platform, under me or an earlier owner." Recording history changes no mode.
3. **Switch** (owner, login under 15 minutes): `POST /admin/v1/checkout-origins/mode` with
   `{"origin": ..., "mode": "same_origin" | "isolated"}`. It ends every checkout in progress on the
   shop, on all its domains: open checkouts, link grants, identify and placement states stop working
   in the switch's transaction, and customers start checkout again. Emailed order links keep working.
   The edge's resolver and page caches of the shop are purged; correctness never depends on the purge.
4. **Rollback** is the same call with `"isolated"`: no readiness needed, the same revocation. Provision
   and verify DNS and TLS for `checkout.<shop>` first, or isolated checkout has no host.

Both calls are audited (`checkout_origin.history_recorded`, `checkout_origin.mode_switched`). The lock
order every checkout transaction follows is in the `checkout_access` module docs.

## 7. Backups and restore

### Local (A29)

| Command | Effect |
|---|---|
| `make backup` | `backups/<UTC timestamp>/`: `app.dump` (`pg_dump -Fc` of database `app`, all schemas incl. `auth`), `minio/public` + `minio/private` (bucket mirrors), `manifest.txt` (git commit, checksum, object counts). Online; stack keeps running. |
| `make restore BACKUP=backups/<ts>` | Into a running stack (intended: fresh, `docker compose down -v && make up`): stops auth/api/worker/edge, recreates database `app` from the dump (owners, grants, RLS as dumped), mirrors the buckets back, starts the stack, enqueues a search rebuild for every tenant. |
| `DRILL_CONFIRM=destroy make backup-drill` | The scripted drill: counts rows of key tables, backs up, **wipes the volumes**, `make up`, restores, verifies row counts + a product page + an image variant + `/readyz`, prints PASS/FAIL and timings. Refuses the default project `ecommerce` unless `DRILL_ALLOW_DEFAULT=1`. |

Not included: Meilisearch (rebuilt from Postgres), Mailpit (test mail), the edge artifact cache
(refilled from the private bucket), roles (created by `init-roles.sh`; passwords from `.env`).
Keep `.env` with the backup: `BETTER_AUTH_SECRET` (encrypted JWT keys) and `SECRETS_KEY`
(webhook secrets) must match the data. A failed restore leaves `app` partial: fix and rerun.

### Production

| Layer | Mechanism |
|---|---|
| Postgres | PlanetScale Postgres PITR (provider) + nightly logical dump (`pg_dump -Fc`) to R2 |
| Dump storage | R2, EU jurisdiction, separate account and bucket, write-only credentials for the dump job, encrypted, retention 30 days |
| Object storage | R2 bucket versioning/replication for `public` and `private` |
| Search | not backed up; rebuild with `api admin reindex` |
| Drill | quarterly restore into a scratch environment, recorded (date, timings, checks) |

| Target | Expectation |
|---|---|
| RPO | ≤ 5 min with PITR; ≤ 24 h when falling back to the logical dump |
| RTO | ≤ 1 h for the database; ≤ 4 h for the full platform incl. search rebuild |

Who: the on-call engineer runs the restore; the platform owner decides on PITR target time and
communicates with merchants. Verify a restore like the drill: row counts of key tables against
the source, a storefront product page and an image, a staff login, `/readyz` `ok`, then watch
`outbox_lag_seconds` and dead jobs for an hour.

## 8. Incidents

Triage checklist:

1. `make ps` (prod: platform status), what was deployed recently, roll back if it correlates.
2. `/readyz` of the api: which dependency fails.
3. Logs by `x-request-id` of a failing request; error rate and latency in metrics.
4. Queue health: `outbox_lag_seconds`, `jobs_lag_seconds`, dead jobs (`/platform/jobs`).

| Failure | Symptom | Action |
|---|---|---|
| Postgres down | `/readyz` 503, API 5xx, worker idles | restore the DB service; worker and outbox resume by themselves |
| Meilisearch down | `/readyz` `degraded`, search 503, rest works | restart; `make admin args="reindex"` if the data was lost |
| MinIO/R2 down | `/readyz` 503, uploads and images fail | restore; stuck media assets are failed by the sweeper, re-upload |
| Mail provider down | emails stay `pending` or `uncertain` (A14), retried; no duplicates by design | fix credentials/provider; check `uncertain` ones manually before resending |
| Outbox stuck | `outbox_lag_seconds` grows | worker logs (dispatcher errors), worker running and leader lock held |
| Dead jobs | `jobs_queue_depth{status="dead"}` grows | read the error, fix, requeue (§3) |
| 429s from one IP | rate-limit hits in logs | abusive client or a merchant integration; block upstream or raise the limit deliberately |

Communicate early (affected merchants, scope, next update time). After the incident write a
short note: timeline, cause, impact, what changes; add follow-ups to `docs/follow-ups.md`.

## 9. Pre-launch checklist (real providers)

M1 is verified locally against mocks (spec §17). Before a real shop launches:

- [ ] **Stripe** (live test mode, then live): Connect onboarding of a merchant; direct charge
      with the application fee on the connected account; webhooks signature-verified; an
      `account.updated` capability loss disables the payment method. Verify: Stripe dashboard
      test payments + webhook delivery log.
- [ ] **Plans of the shops**: section 5d in test mode. Built from Stripe's public documents and only tried against
      `apps/mocks` and the parameter check of stripe-mock. Verify with a real account: a plan bought in the trial (the
      first invoice comes when the trial ends), a change to a larger and a smaller plan in the portal, during the trial
      too, a card that fails until the last retry, and a cancellation.
- [ ] **TatraPay**: set `TATRAPAY_RETURN_URL` to the public https address of the API plus
      `/webhooks/tatrapay/return`. With `docker-compose.yml` an empty value keeps TatraPay off; left
      out, it falls back to a local address and the API does not start in production. Each merchant
      adds that exact address to their application at Tatra banka, which can need about an hour to
      accept it. Refunds are sent from the merchant's own bank.
- [ ] **PayPal**: set `PAYPAL_NOTIFY_URL` to the public https address of the API plus
      `/webhooks/paypal`. With `docker-compose.yml` an empty value keeps PayPal off; left out, it
      falls back to a local address and the API does not start in production. Our server registers
      it at PayPal, with an ending of its own for each merchant.
- [ ] **Besteron**: set `BESTERON_NOTIFY_URL` to the public https address of the API plus
      `/webhooks/besteron` and `BESTERON_API_URL` to `https://SERVICE.besteron.com/api/v1`; the word
      `SERVICE` stays in it. With `docker-compose.yml` an empty notify address keeps Besteron off;
      left out, both fall back to local addresses and the API does not start in production. Built
      from Besteron's public documents and only tried against `apps/mocks`. Verify with a real
      account before a shop launches: both keys, one payment by bank and one by card, a payment left
      to run out, and the message that arrives without the shopper's return. Refunds are sent by hand.
- [ ] **GoPay**: set `GOPAY_NOTIFY_URL` to the public https address of the API plus
      `/webhooks/gopay`. With `docker-compose.yml` an empty value keeps GoPay off; left out, it
      falls back to a local address and the API does not start in production. Built from GoPay's
      public documents (API v4) and only tried against `apps/mocks`. Verify with a real account
      before a shop launches: whether the merchant's keys work with v4, one payment by card, one by
      bank and one by QR code, an untouched payment that has to end after an hour, a part of a card
      payment returned on the same day and some days later.
- [ ] **Google Search Console** (optional): built from Google's public documents and only tried
      against `apps/mocks`. To switch it on:
      1. In Google Cloud create a project (or take the platform's) and enable the
         **Google Search Console API** in it.
      2. Create a service account in the project, without any role in the project, and a JSON key
         for it. An organisation policy may forbid keys
         (`iam.disableServiceAccountKeyCreation`); allow it for this project.
      3. Set `SEARCH_CONSOLE_EMAIL` to `client_email` and `SEARCH_CONSOLE_PRIVATE_KEY` to
         `private_key` of the JSON file, on one line with its `\n`, for the API and the worker.
         Then destroy the file. With `docker-compose.yml` two empty values keep the feature off;
         left out, they fall back to the stand-in and the API does not start in production.
      4. With `docker-compose.yml` set `SEARCH_CONSOLE_API_URL` to
         `https://www.googleapis.com/webmasters/v3` and `SEARCH_CONSOLE_TOKEN_URL` to
         `https://oauth2.googleapis.com/token`: empty or left out they fall back to the stand-in and
         the API does not start in production. Without compose these two are the defaults.
      Verify with one real property: adding the account as a restricted user, a refused property,
      the first read of 28 days and the numbers of one day against Search Console itself. Look at
      the quota page of the project after the first shops: page and search together are Google's
      most expensive question.
- [ ] **Theme code on GitHub** (optional): built from GitHub's public documents and only tried
      against `apps/mocks`. With `docker-compose.yml` five empty values (`GITHUB_APP_SLUG`,
      `_CLIENT_ID`, `_CLIENT_SECRET`, `_PRIVATE_KEY`, `_WEBHOOK_SECRET`) keep the feature off; left
      out, they fall back to the stand-in and the API and the worker do not start in production. If
      only some are set, the start stops and names the missing one. To switch it on:
      1. On GitHub, in the organisation that runs the platform: Settings → Developer settings →
         GitHub Apps → New GitHub App. Its name is what merchants see.
      2. **Callback URL**: the origin of the admin plus `/themes/github/return`, without wildcard
         matching. Leave "Expire user authorization tokens" on. Turn on **Request user authorization
         (OAuth) during installation**; the setup URL then stays empty.
      3. **Webhook**: active, URL the public https address of the API plus `/webhooks/github`,
         secret from `openssl rand -hex 32`, SSL verification on.
      4. **Repository permissions**: Contents read and write, Commit statuses read and write, Pull
         requests read and write, Metadata read-only. No others. **Subscribe to events**: Push only.
         **Where can this app be installed**: Any account.
      5. After "Create GitHub App": generate a client secret and a private key (a `.pem` file).
      6. Set for the API and the worker: `GITHUB_APP_SLUG` = the last part of the app's public
         address `github.com/apps/<slug>`; `GITHUB_APP_CLIENT_ID` = "Client ID" (not "App ID");
         `GITHUB_APP_CLIENT_SECRET`; `GITHUB_APP_PRIVATE_KEY` = the content of the file on one line,
         with `\n` for its line breaks (`awk 1 ORS='\\n' key.pem`); `GITHUB_APP_WEBHOOK_SECRET` =
         the secret of step 3. Then destroy the file.
      7. With `docker-compose.yml` also set `GITHUB_APP_API_URL=https://api.github.com`,
         `GITHUB_APP_WEB_URL=https://github.com` and
         `GITHUB_APP_TOKEN_URL=https://github.com/login/oauth/access_token`: left out they fall back
         to the stand-in and the start stops in production. Without compose these are the defaults.
      Verify with one real repository before you tell merchants: an account without the app (it has to
      lead through the installation and back), an empty repository, a push with its status on the
      commit, a private repository (the archive comes from another host), a version published in the
      admin, one published after the branch moved on (a pull request), a protected branch, and the
      app removed from the repository. In the app's settings, "Advanced" lists every webhook and its
      answer.
- [ ] **Ecomail**: set `ECOMAIL_NOTIFY_URL` to the public https address of the API plus
      `/webhooks/ecomail`. With `docker-compose.yml` an empty value leaves the webhook out (changes at
      Ecomail then arrive with the hourly read); left out, `ECOMAIL_API_URL` and it fall back to local
      addresses and the API does not start in production, so set `ECOMAIL_API_URL` to
      `https://api2.ecomailapp.cz/`. Built from Ecomail's public documents (API v2) and only tried
      against `apps/mocks`. Verify with a real account before a shop launches: a confirmed subscriber
      on a list with double opt-in, an unsubscription in both directions, coming back after one (the
      date of leaving comes from `POST /search`), the language in the custom field `LANGUAGE`, a second
      page of `/lists/{id}/subscribers`, a deleted contact, and the answer to a wrong key.
      A connection is one key and one list. When the merchant ends it, the worker does a last exchange
      and then deletes the key. When Ecomail refuses the key, or gives no good answer for 15 minutes, the
      rest goes to "Do at Ecomail by hand" on the page Ecomail (`ecomail_removals.by_hand`) until an
      administrator confirms it. Ended connections stay in `ecomail_connections` without a key: an erased
      person from their time has to be deleted there by hand too.
- [ ] **Sign-in with Google** (customers, one Google project for the whole platform):
      1. In [Google Cloud](https://console.cloud.google.com/) create a project, then open Google Auth
         Platform. Branding: app name, support e-mail, the platform's home page, privacy policy and
         terms, and the platform's domain under authorized domains (confirm its ownership in Search
         Console). Audience: external, published to production. Data access: only `openid` and
         `.../auth/userinfo.email`.
      2. Clients: create one of the type "Web application". The only authorized redirect URI is the
         public https address of the API plus `/sign-in/google/return`. No JavaScript origins.
      3. On the api service set `GOOGLE_CLIENT_ID`, `GOOGLE_CLIENT_SECRET` (shown once) and
         `GOOGLE_RETURN_URL` to that exact address, letter for letter; `redirect_uri_mismatch` at
         Google means they differ. Set `GOOGLE_ISSUER_URL` to an empty value.
      With `docker-compose.yml` an empty id and secret keep Google off; left out, all four fall back
      to the local stand-in and the API does not start in production. Built from Google's public
      documentation and only tried against `apps/mocks`. Verify with a real account before a shop
      launches: a first sign-in with its e-mail, a second one without, a refusal on Google's page,
      and that the page names the platform. To change the secret, add a second one at Google, set
      it, restart the api, then delete the old one. Turning it off (both empty) leaves the
      connections stored and customers sign in with the e-mail link.
- [ ] **Packeta + PPL**: sandbox labels and tracking; the real Packeta widget (`library.js` +
      callback) in the checkout CSP; the chosen pickup point verified against the API. Verify:
      test order end to end, label PDF, tracking status. WP12 specifics: the request shapes of
      `createPacket` / `packetLabelPdf` / `packetStatus`, the widget validation endpoint
      (`PACKETA_VALIDATE_URL`), the home-delivery carrier ids (CZ 106, SK 131), COD amounts
      (Packeta may require whole CZK) and the PPL CPL batch/label/tracking fields
      (`PPL_API_URL`, OAuth scope `myapi2`) were built from public docs and are only exercised
      against `apps/mocks`; carrier-side cancellation of a voided label is manual (portal).
      Real COD payout files (Packeta/PPL) still go through the generic CSV import.
- [ ] **AI theme editing**: the manual smoke of §6d with a real key (the loop only ran against
      the scripted fake agent); Opus 5.5 tool-use behaviour (no forced tool choice, preserved
      thinking blocks echoed unchanged) and the prompt cache hit rate.
- [ ] **SES**: domain verified with DKIM, SPF, DMARC; production access granted; a
      configuration set per stream publishes Bounce + Complaint to an SNS topic with an HTTPS
      subscription `https://ses:<MAIL_EVENTS_SECRET>@api.<domain>/webhooks/ses` (confirm the
      subscription by hand; confirmation URLs are never logged). Set `MAIL_EVENTS_TOPIC_ARNS`
      to the topic ARNs (production refuses `MAIL_EVENTS_SECRET` without them) and keep the
      topics on SNS signature version 2 (`SignatureVersion` attribute = 2). Verify:
      mail-tester score, a bounce to `bounce@simulator.amazonses.com` shows in Admin → Emails →
      Suppressions; a campaign to Gmail shows the one-click "Unsubscribe" (RFC 8058).
- [ ] **QR payments**: SPAYD and PAY by square codes scanned with several CZ/SK banking apps
      (amount, IBAN, VS, message). Verify: screenshots per bank.
- [ ] **ČNB rates**: the daily fixing URL (`CNB_RATES_URL`), weekends/holidays (last fixing
      used), a supply dated today before ~14:30 waits for that day's fixing (the order shows
      `invoice_delayed`). Verify: a holiday date against the ČNB site.
- [ ] **ECB rates**: the euro reference rates (`ECB_RATES_URL`) for the VAT in euros on a Slovak
      VAT payer's documents in another currency: the last rate published before the tax point.
      Verify: a tax point on a Monday against Friday's rate on the ECB site.
- [ ] **VIES** (company purchases): the VAT number check (`VIES_API_URL`, default the European
      Commission's REST API) is reachable from the API host. Verify: a checkout with a real VAT
      number of another EU country shows the price without VAT; without access to VIES the same
      order goes through with VAT.
- [ ] **Legal review** of the templates: terms, privacy, cookies, withdrawal form, complaints.
- [ ] **Accountant review**: VAT setup (OSS / distance-sales mode, tax categories) and the
      invoice templates (A17): **the Typst templates require accountant approval before real
      use** (`crates/commerce/src/documents/templates`, samples in `samples/`). Open points to
      confirm: COD cash rounding happens at collection after the dispatch invoice (outside the
      VAT base by default), credit notes use the original invoice's ČNB rate, prefixes `FV` /
      `DB`. Verify: sample invoices and credit notes signed off.
- [ ] **Regulatory status**: EET 2.0 (CZ) and SK e-invoicing (from Jan 2027) checked for the
      launch date.
- [ ] **Domain + TLS**: real domain on Cloudflare for SaaS, certificates issued, HSTS.
      Merchants connect their own domains in the admin; set for the API and the worker:
      `DOMAIN_CNAME_TARGET`, the host they point `<host>` and `checkout.<host>` at (without it the
      admin answers 503 and nobody can add a domain); `DOMAIN_APEX_ADDRESSES`, the addresses for a
      domain without `www` (without them such a domain is refused with the advice to connect
      `www`); `DNS_QUERY_URL`, a DNS over HTTPS resolver with JSON answers (without it
      `https://cloudflare-dns.com/dns-query`). Both hosts need a certificate: a domain works, and
      can become the main one, only after the worker saw a valid one on each.
- [ ] **Shop domain**: with `SELF_SIGNUP=1` the API starts in production only with `SHOP_DOMAIN`,
      the domain under which new shops live (`<slug>.<SHOP_DOMAIN>`); set the same value for the
      worker. Changing it later moves only new shops. The platform does not check these addresses
      by itself, it shows them as working at once, so before sign-up is turned on:
      1. DNS: `*.<SHOP_DOMAIN>` and `checkout.<slug>.<SHOP_DOMAIN>` lead to the edge. A DNS wildcard
         covers both levels, unless a more specific name exists.
      2. Certificates: `*.<SHOP_DOMAIN>` covers the shops and the theme previews
         (`preview-<n>--<slug>.<SHOP_DOMAIN>`). A certificate wildcard covers one level only, so
         `checkout.<slug>.<SHOP_DOMAIN>`, where a shop's checkout runs in the isolated mode (§6e),
         needs a certificate of its own for every new shop, issued on demand or by automation.
         Without it nobody can pay in a new shop.
      3. Use a domain that serves nothing else, not the one of the admin, the auth service or
         `ACCOUNT_DOMAIN`'s parent: shops run their own theme code and could set cookies for the whole
         domain. Ask for it to be added to the Public Suffix List. `ACCOUNT_DOMAIN` may not be the
         same domain or a parent of it; the API refuses to start.
      4. `PREVIEW_FRAME_SRC` of the admin is `https://*.<SHOP_DOMAIN>`.
      5. The browser checks of the theme builder resolve only `*.localhost` to the preview proxy
         (`apps/theme-builder/src/pipeline.ts`, `docker/caddy/PreviewOnly.Caddyfile`); the managed
         runtime of "Theme runtime" below has to know `*.<SHOP_DOMAIN>`.

      Verify: sign up with a new address, open the shop, a theme preview and the checkout, and pay a
      test order.
- [ ] **Secrets**: `SECRETS_KEY`, `BETTER_AUTH_SECRET`, service tokens freshly generated, none
      from `.env.example`; stored in the secret manager.
- [ ] **Prod mode**: `APP_ENV=prod` refuses the fake payment gateway (boot fails) and ignores
      `SAFE_FETCH_ALLOW_HOSTS` (warning in the log). Verify both.
- [ ] **Theme runtime**: run merchant-authored themes on managed Workers with verified CPU,
      memory and wall-clock enforcement, or isolate each runtime in a separate gVisor/Firecracker
      process with hard per-instance limits, kill-on-deadline and bounded admission. The local
      Miniflare entrypoint refuses `APP_ENV=prod` because it does not provide these guarantees;
      deploy a managed runtime before exposing themes to production traffic. Build sandboxes
      likewise need gVisor/Firecracker on separate hosts;
      plain Docker is a local-development implementation only.
- [ ] **AI provider**: provision a scoped real API key in the secret manager, set tenant monthly
      quotas and a cost budget, and run the §6d real-provider prompt table and review/publish
      workflow on a disposable tenant. Verify the feature is disabled without a key in prod.
- [ ] **Backups**: PITR enabled, nightly dump running, a restore drill done (§7).
- [ ] **Monitoring**: `/metrics` scraped, the alerts of §2 routed to on-call.
- [ ] **Rate limits** reviewed for the expected traffic (storefront, auth, admin).
