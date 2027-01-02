# EU Commerce Platform

Multi-tenant e-commerce SaaS for small and medium CZ/SK shops, EU-ready. A Rust (axum + sqlx)
modular monolith with a Postgres database, a background worker, generated TypeScript API
clients, and a local Docker stack that mirrors production.

Design: [`docs/superpowers/specs/2026-09-24-platform-design.md`](docs/superpowers/specs/2026-09-24-platform-design.md).

## Layout

```text
crates/commerce   business modules (no HTTP, no framework types)
crates/platform   config, problem+json errors, tracing, db pool, S3 storage, health checks
crates/api        axum binary: health, OpenAPI, Admin, Storefront and Internal APIs, superadmin CLI + demo seed
crates/worker     job runner, outbox dispatcher, cron leader
crates/testkit    shared test helpers
migrations/       sqlx migrations (run as app_owner)
packages/         shared TS config, generated API clients, storefront SDK, theme-kit (artifacts + gates)
apps/auth         Better Auth (Hono): staff sign-in, magic links, TOTP, EdDSA JWTs + JWKS
apps/mocks        third-party API stand-ins (incl. a DNS TXT stub)
examples/         a sample app for developers, which the seed puts into the local app catalog
apps/edge         storefront edge: Node + Miniflare gateway (tenancy, cache, headers, checkout handoff)
apps/docs         site for developers (Starlight), made from the code and openapi.json
apps/theme-builder disposable theme build/check pipeline and Docker policy proxy
apps/checkout     platform checkout app (Astro + Solid) served on checkout.<shop>
themes/conversion default Astro + Solid theme, "high click-conversion" (the template merchants fork)
docker/           Dockerfiles, Caddyfile, Postgres init script
```

## Prerequisites

- Docker with Compose v2
- Rust stable (`rustup`), plus `sqlx-cli` for `make migrate`:
  `cargo install sqlx-cli --no-default-features --features rustls,postgres --locked`
- Node 24 and pnpm 11 (`corepack enable` picks the pinned version)
- `flock` for `pnpm verify` and worktree setup (util-linux; macOS: `brew install flock`), `psql` for
  worktrees
- bash 4.4+ for `pnpm verify` and the worktree cleanup commands (`worktree:teardown`, `worktree:tidy`,
  `scripts/worktree.sh sweep`); macOS ships 3.2, so `brew install bash`
- PHP 8 and Python 3, optional: the tests of `apps/docs` run its webhook samples and skip a language that is missing
- `cargo install --locked cargo-nextest sccache cargo-sweep cargo-hakari`: nextest runs
  `make test-rust` and `make test-search`; sccache caches worktree builds; cargo-sweep bounds
  `pnpm verify`'s target dir; cargo-hakari regenerates
  `crates/workspace-hack`

## Quick start

```bash
git config core.hooksPath .githooks   # refuses pushes to main; `pnpm install` also sets it
pnpm install
make up          # builds images, starts everything, waits until healthy (creates .env on first run)
make seed        # 60-product CZ/SK shop, images, legal pages, payments and published artifacts
curl http://api.localhost:8080/healthz
curl http://api.localhost:8080/readyz
make down
```

`*.localhost` resolves to loopback without `/etc/hosts` edits. Open
`http://demo.localhost:8080` and `http://admin.localhost:8080`; use the magic link for
`owner@lnen.example` in Mailpit (`http://mail.localhost:8080`). `make seed` is safe to rerun.

## Local URLs (default ports)

| URL | What |
|---|---|
| http://admin.localhost:8080 | Admin SPA; Better Auth is also served here under `/api/auth/*` (first-party session cookie) |
| http://api.localhost:8080 | Rust API (`/healthz`, `/readyz`, `/openapi.json`, `/docs` Swagger UI, `/admin/v1`) |
| http://developers.localhost:8080 | Site for developers (`apps/docs`): themes, API, webhooks, apps, reference, `/llms.txt` |
| http://auth.localhost:8080 | Better Auth directly (JWKS at `/api/auth/jwks`) |
| http://mail.localhost:8080 | Mailpit UI (also http://localhost:58025) |
| http://s3.localhost:8080 | MinIO S3 API (`public` bucket is anonymously readable) |
| http://localhost:59001 | MinIO console (`MINIO_ROOT_USER` / `MINIO_ROOT_PASSWORD` from `.env`) |
| localhost:55432 | Postgres (`app` and `app_test` databases) |
| http://localhost:57700 | Meilisearch |
| http://localhost:12111 | stripe-mock |
| http://demo.localhost:8080, http://demo-sk.localhost:8080 | Demo shop (CZ / SK market), after `make seed` |
| http://checkout.demo.localhost:8080 | Checkout origin (reached through the cart's "K pokladně"): one-page checkout, order pages `/o/<token>`, account |
| http://mocks.localhost:8080/packeta/ | Packeta pickup-point widget mock (`PACKETA_WIDGET_URL`) |
| https://demo.localhost:8443 | TLS + HTTP/2 shop (local CA; used by `make perf`) |

Local checkout (WP10) pays through the fake gateway (`PAYMENTS_FAKE=1`, refused with
`APP_ENV=prod`): its page `/_p/fake-pay/<attempt>` has Pay / Fail buttons. Unpaid orders expire
after the method's payment window (fake: 60 min) and release their stock.

AI helpers (WP22) use the Anthropic API when `ANTHROPIC_API_KEY` is set in `.env`; without it
the admin runs them against a deterministic fake provider ("Demo AI"). Quotas, the threat model
and a manual smoke test with a real key: [`docs/decisions/ai-helpers.md`](docs/decisions/ai-helpers.md).
Theme editing uses the fake agent locally: Admin → Theme → Change with AI creates a checked
revision, shows its diff and report, then requires acceptance before publish. M3 acceptance
coverage is mapped in [`docs/acceptance/m3.md`](docs/acceptance/m3.md); production sandbox and
provider requirements are in [`docs/runbook.md`](docs/runbook.md).

Payment adapters (WP11):
- **Stripe**: without `STRIPE_SECRET_KEY` the API talks to stripe-mock and the order page shows
  a "Stripe – testovací simulátor" box whose buttons make the API sign a Stripe-shaped event with
  `STRIPE_WEBHOOK_SECRET` and receive it through the real webhook path (`POST
  api.localhost/webhooks/stripe` → `platform.provider_events` → worker). `make seed` onboards the
  demo shop through the same path. With a real **test** key (`STRIPE_SECRET_KEY=sk_test_…`,
  `STRIPE_PUBLISHABLE_KEY`, and the Connect webhook secret from
  `stripe listen --forward-connect-to http://api.localhost:8080/webhooks/stripe`) the admin's
  "Connect Stripe" opens Stripe-hosted onboarding and the order page mounts the real Payment
  Element. The Connect webhook needs these events: `charge.succeeded`, `payment_intent.succeeded`,
  `payment_intent.payment_failed`, `payment_intent.canceled`, `charge.refunded`, `refund.created`,
  `refund.updated`, `refund.failed`, `charge.refund.updated`, `account.updated`.
- **Bank transfer**: the demo markets have receiving accounts; the order page and email show the
  variable symbol (= order number) with a SPAYD (CZK) or PAY by square (EUR) QR code. Pay an
  order by uploading a statement (camt.053, Fio CSV, GPC) under Admin → Bank transactions, or
  set a Fio API token on the account (the worker polls `FIO_API_URL`; locally the mock, where
  `POST mocks:4010/fio/_transactions` adds incoming payments). Unmatched, short or excess
  payments wait under Admin → Payment exceptions. Reminders go out on day 3 and 6.
- **Cash on delivery**: the order detail records delivered → collected (tender, collector; cash
  is rounded) → remitted; `POST /admin/v1/cod-reports` takes a carrier CSV.

First run of the demo shop: `make up && make seed`. The seed owner
(`owner@lnen.example`) gets a magic link in Mailpit. `api.localhost` does not expose the
Storefront API: browsers reach it only through the edge (`/_p/*`, spec A4).

`/internal/*` on `api` and `auth` is
never proxied by Caddy; it is for services on the compose network only. The storefront runtime
contract (artifacts, bindings, cache policy, handoff, budget numbers) is documented in
[`docs/decisions/runtime-contract.md`](docs/decisions/runtime-contract.md). Every host port is configurable in `.env`
(see `.env.example`).

All published ports bind to `127.0.0.1` only, because the stack runs with well-known local
credentials. To reach it from another machine (a phone on your LAN, a VM), set
`HOST_BIND=0.0.0.0` (or one LAN IP) in `.env` and run `make up` again. Do that only on a
trusted network.

## Common commands

| Command | What it does |
|---|---|
| `make up` / `make down` | Start / stop the full stack (`docker compose down -v` also wipes data) |
| `make dev-infra` | Dependencies only; then `make api-native` against them (see below) |
| `make migrate` | Apply migrations as `app_owner` |
| `make test` | Rust tests (on a throwaway Postgres; need Docker and the stripe-mock of `make dev-infra`) + vitest |
| `make test-search` | Search integration tests + cs/sk relevance fixtures against the real Meilisearch (`make dev-infra`) |
| `make lint` | rustfmt check, clippy `-D warnings`, Biome, TS typecheck |
| `make fmt` | Format Rust and TS |
| `make openapi` | Regenerate `openapi.json` and the TS clients; commit the result |
| `make openapi-check` | Fail if the generated clients are stale (runs in CI) |
| `pnpm verify <PR#> [--full]` | Optional for now: test a PR on a throwaway stack and record `local-verify` (runbook "Verify") |
| `make sqlx-prepare` | Refresh `.sqlx/` (offline `query!` data) after SQL changes; commit it |
| `cargo hakari generate && cargo hakari manage-deps` | Refresh `crates/workspace-hack` after dependency changes; commit it (CI checks) |
| `make admin args="..."` | Superadmin CLI in the api container (see below) |
| `make logs s=api`, `make ps` | Logs / status |
| `make seed` | Create or complete the demo shop and publish theme/checkout artifacts; idempotent |
| `make theme-build` | Rebuild and publish theme/checkout artifacts after changing their source |
| `make e2e` | Full four-worker Playwright suite (`e2e/`) against `make up && make seed` |
| `make perf` | Serial Lighthouse mobile, JS budget and axe gate over HTTPS/h2 |
| `scripts/smoke-images.sh` | Boot built images with optional dependencies absent; assert degraded readiness |

Running the API natively against `make dev-infra`: `make migrate`, then `make api-native`
(`127.0.0.1:8000` by default, `API_PORT=...` to change it). It reads ports and credentials from
`.env`. Staff invitations answer `503` natively: the auth service's `/internal` API is not proxied
by Caddy.

## Worktrees

A linked git worktree (Claude Code, Codex, Conductor or a plain `git worktree add`) shares the main
checkout's stack and gets its own dev database and API port:

```bash
pnpm worktree:setup      # once per worktree, safe to rerun
make api-native          # this branch's API on its own port and database
pnpm worktree:teardown   # drop the worktree's database and target/, then remove the worktree
pnpm worktree:prune      # drop databases of worktrees git no longer lists (--dry-run to preview)
scripts/worktree.sh sweep  # drop target/ of every linked worktree with nothing built for 14 days (--dry-run)
pnpm worktree:tidy       # this worktree: drop target/ once HEAD is a merged PR's head or it is over 10 GB (--dry-run)
```

- Setup symlinks `.env` to the main checkout's, installs packages, creates `app_wt_<name>_<hash>`
  on the shared Postgres, migrates it with the branch's migrations and records it and the API port
  (wtdev's, if installed) in `.env.worktree.local`. `make migrate` and `make api-native` use them.
- The Makefile reads `.env.example` before `.env`, so a key a branch adds to `.env.example` has its
  default even when the main checkout's `.env` predates it; values in `.env` still win.
- Until setup has run, `make` in a worktree stops and asks for it. Compose targets (`make up`,
  `down`, `dev-infra`, `seed`, `logs`, ...) and `backup`/`restore` always refuse: the worktree
  shares the main checkout's `COMPOSE_PROJECT_NAME`, so they would act on its stack. A worktree
  whose `.env` sets its own `COMPOSE_PROJECT_NAME`, like the one `pnpm verify` builds, runs its
  own stack and is not restricted.
- Meilisearch, MinIO, Mailpit and the auth service stay shared with the main checkout.
- `make test-rust` and `make test-search` start a Postgres of their own in Docker
  (`scripts/with-test-db.sh`) and remove it afterwards, so runs from different checkouts do not
  wait for each other and never touch the shared server. The server has every migration applied
  before the first test, and each `#[sqlx::test]` gets a copy. A test that needs a database without
  migrations uses `migrations = false` and calls `testkit::unmigrated` first.
- To debug one test and keep its database after a failure, run it against the shared server, where
  sqlx applies the migrations itself:
  `DATABASE_URL=postgres://app_owner:<password>@localhost:<PG_PORT>/app_test cargo nextest run <test>`.
- Setup also writes `.cargo/worktree.toml` (gitignored, included by `.cargo/config.toml`):
  `sccache` as rustc wrapper, cache in `~/.cache/sccache` capped at 30 GB, so a new worktree takes
  compiled dependencies from the cache. Workspace crates still build incrementally (a test compile
  after a one-line edit takes seconds, not a minute), so `target/` grows with edits; `pnpm
  worktree:tidy` keeps it in check. `pnpm verify` builds without incremental, where every crate
  comes from sccache. The main checkout has no such file. Without `sccache` on `PATH`, setup warns
  and writes no wrapper.
- Tidy asks GitHub whether HEAD is the head commit of a merged PR. Offline, without `gh`, or on an
  unmerged HEAD it only applies the 10 GB cap. Tidy, sweep and teardown delete the whole
  `target/` (the next build takes dependencies from sccache) and skip it while a cargo build in
  that worktree holds its lock, e.g. a dev server rebuilding.

## Tenants and staff sign-in

With `SELF_SIGNUP=1` (local default) a merchant signs up in the admin (`/signup`), names the country,
and the shop starts with its market, currency, price list and language at `<slug>.<SHOP_DOMAIN>`.
A superadmin can also create a tenant, always with a CZ market, and an owner, who gets a magic link
by email:

```bash
make admin args="create-tenant --slug demo --name 'Demo shop' --owner-email owner@example.com"
# open the link from http://mail.localhost:8080; it signs in and verifies the address
make admin args="add-domain --tenant demo --host shop.example.cz"      # prints the TXT record
make admin args="verify-domain --host shop.example.cz"                 # checks the TXT record
```

An owner does the same in the admin (Settings, Markets). The worker checks a new domain by itself
for three days: the TXT record, the addresses of `<host>` and `checkout.<host>`, and that both
answer with a valid certificate. Only then can it become the main domain. `DOMAIN_CNAME_TARGET` and
`DOMAIN_APEX_ADDRESSES` are what merchants point at; `DNS_QUERY_URL` is the DNS over HTTPS
resolver (default Cloudflare). Locally both checks ask the mocks service (`PUT /dns/records`,
`PUT /certificates`).

Owners and admins invite more staff from the admin SPA (Staff screen) or with
`POST /admin/v1/staff/invitations`; a shop always keeps at least one owner.

The admin SPA at http://admin.localhost:8080 (and anything else) gets a 5-minute JWT from
`GET http://admin.localhost:8080/api/auth/token` (session cookie) and calls the Admin API with
`Authorization: Bearer <jwt>` and `X-Tenant-Id: <tenant uuid>`. Mutations accept an
`Idempotency-Key` header. `scripts/smoke-staff-flow.sh` runs the whole flow against the stack,
including the cross-tenant 403.

## Catalog and media

Products are written as one document (`POST /admin/v1/products`, `PUT /admin/v1/products/{id}`):
attributes, GPSR, translations, options, variants (kept by `id`), categories, media order,
parameter values and per-country tax categories (`GET /admin/v1/tax-categories`, EU-27 rates
seeded in the migration; unmapped countries use `standard`).

Images: `POST /admin/v1/assets/uploads` returns a presigned `PUT` URL into the private bucket
(`http://s3.localhost:8080/private/...`), `POST /admin/v1/assets/{id}/complete` verifies the file
and the worker writes AVIF/WebP/JPEG (or PNG) variants at 160-1920 px to the public bucket
(`http://s3.localhost:8080/public/media/...`). `scripts/smoke-catalog.sh` runs the whole flow.

## Database roles and tenancy

`app_owner` owns the databases, every table and function, and runs migrations. `app_runtime` is
what the API, worker and CLI connect as: it owns nothing and has no `BYPASSRLS`. `auth_service`
(Better Auth) owns only the `auth` schema.

Tenant tables live in `public` with `tenant_id`, a `tenant_isolation` policy and forced RLS (a
test enforces this for every table). Code reaches them only through `platform::db::tenant_tx`,
which sets the transaction-local `app.tenant_id`; without it, queries fail. The `queue` schema
(outbox, jobs) is reachable only through `SECURITY DEFINER` functions.

## Conventions

- Errors are RFC 9457 `application/problem+json` with a stable `code`.
- TS API clients are generated from the Rust OpenAPI document and committed; CI fails when stale.
- Build and test parallelism is capped (`CARGO_BUILD_JOBS=6`).

## Architecture and operations

The edge resolves a shop domain, serves its immutable theme artifact and forwards only allowed
storefront operations to the API. The API owns business logic and Postgres transactions; the
worker handles outbox events, media, mail and scheduled jobs. Better Auth serves staff identity.
Checkout and customer sessions stay on `checkout.<shop>`; theme code on the shop origin never gets
those credentials. See [the runtime contract](docs/decisions/runtime-contract.md) and
[the runbook](docs/runbook.md) for the request flow, health, metrics, backup, restore and incidents.

## Known limits

The local pilot uses Stripe, carrier, bank and mail mocks. Real provider credentials, signatures,
QR scans, legal templates, invoice/VAT treatment and production backups require the
[pre-launch checks](docs/runbook.md#9-pre-launch-checklist-real-providers). Search is temporarily
degraded while Meilisearch is unavailable or being rebuilt; the rest of the shop stays available.
The default theme has a lab performance gate, but field Web Vitals need real traffic.
