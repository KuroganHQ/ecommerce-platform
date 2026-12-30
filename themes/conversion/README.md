# Conversion theme (platform default)

The "high click-conversion" storefront every shop starts with, and the template merchants fork and the AI editor
changes (spec §9, §12.3). Astro (`output: server`) on the Cloudflare adapter, Solid islands,
Tailwind 4. It runs as an untrusted worker behind the platform edge: it gets page models through
one restricted binding and nothing else (`docs/decisions/runtime-contract.md`).

Visual family: **conversion** (placements from the "E-commerce Conversion UI" Figma file, 2026
look from `prototypes/conversion-refresh/`). White ground, ink chrome and primary calls to
action, Figtree, soft photo boxes and pill buttons, the price above the name, one cobalt only on
the money action (add to cart, checkout, white label), red only on a claimed reduction. The shop's real promises (free delivery
threshold, returns, payments) repeat in a grey strip under the header and above the footer, and
sit in the buy panel. No fake urgency: no countdowns, no "people are looking", no invented stock
numbers; stock is shown as it is, reductions only with an Omnibus reference price.

Sections of the design without platform data are left out: shop-wide testimonials, review
platform badges (Google, Trustpilot), brand logos, Instagram, quantity tiers, add-on and
warranty upsells, product feature blocks.

## Structure

```text
theme.tokens.json        design tokens (colours, fonts, radii) → CSS variables, also used by checkout
astro.config.mjs         platform-owned (adapter, islands, no inline styles, no prefetch)
package.json             platform-owned (dependencies are locked)
public/                  static files served by the edge (favicon)
src/
  layouts/Base.astro     <head> from the page model's seo, skip link, header, main, footer,
                         consent banner, RUM
  pages/                 required routes: / · /c/[...slug] · /p/[slug] · /search ·
                         /pages/[slug] · /blog · /blog/[slug] · 404
  theme/                 the presets and the chosen one (docs/decisions/theme-presets.md)
  variants/<part>/       the layouts of the header, product card, product page top (`gallery`),
                         home sections and listing; `lib/theme.ts` says which one is in use
  components/            server-rendered building blocks (no JS):
    Header, Footer         logo, search, account, cart, category nav, popover sheet;
                           newsletter as a plain form (the edge redirects back with the outcome)
    TrustStrip             delivery threshold / returns / payments strip (header and footer)
    ProductCard, ProductGrid, StockLine
    Listing, Facets        category + search pages: one GET form with the filter sidebar (sheet on
                           phones), sort, progress + pagination
    SizeGuide              the page with sizes as a <dialog>; Sheets opens it from the link in BuyBox
    ProductDetails, TrustRow, Breadcrumbs, RecommendationSlot, Prose, Icon
  sections/<type>.astro    one file per section type of the home page and of content pages
  sections/custom/         components: sections with settings of their own (see "Components")
  islands/               Solid islands (the only JavaScript on the page)
    SearchBox              typeahead (ARIA combobox) over a plain GET form
    MiniCart               cart button with count; loads CartDrawer (<dialog>: lines, free-delivery
                           progress, checkout) on first open
    BuyBox                 price, variant picker, add to cart, sticky phone buy bar
    Gallery                scroll-snap gallery, thumbnails, arrows/keys
    FacetForm              behaviour only: submit on change (desktop), close dropdowns
    RecentlyViewed         gate: loads RecentlyViewedList only with `personalization` consent
    Sheets                 behaviour only: a popover sheet closes when focus leaves it, the size guide opens
    Rum                    Web Vitals for consented, sampled visits (loads web-vitals lazily)
  lib/
    storefront.ts          page-model access (SDK) + JSON-LD serializer
    i18n.ts                t() / tn() / href() for a page — all strings come from the catalog
    images.ts              every `sizes` value (keep in sync with grid/container widths)
    icons.ts, Icon.tsx     the icon set (own drawings, stroke paths)
    cart-store.ts          cart signal shared by islands
    product-store.ts       selected variant photo shared by BuyBox and Gallery
  styles/global.css      Tailwind entry, token mapping, building-block utilities
```

## Contract (what an edit may and may not do)

Enforced by `theme-kit lint`, `astro check`, the edge runtime and `make perf`
(`scripts/theme-gates.sh`):

- Edit only `src/**`, `public/**` and `theme.tokens.json`. `package.json` and
  `astro.config.mjs` belong to the platform; no new dependencies.
- **Data only through `@platform/storefront-sdk`** (`storefront(Astro.request)` in pages,
  `/_p/*` helpers in islands). No `fetch` to other origins, no URL imports, no WebSocket.
  The runtime blocks them anyway (CSP `connect-src 'self'`, no outbound network).
- **No inline scripts or event-handler attributes** (CSP). Behaviour goes into an island.
- **No cookies or device storage** in theme code. Consent is the SDK's
  (`consentStorage("personalization")` for anything remembered on the device, A20).
- `set:html` only for platform-sanitized HTML (`description_html`, `content_html`) and
  `jsonLd()`.
- **Every visible string from the catalog**: `const { t, tn } = i18n(shop)`; islands get the
  subset they use via `pick([...])`. Plural forms: `tn("listing.count", n)` reads
  `listing.count.one|few|many|other`. New strings are added to
  `crates/commerce/src/storefront/messages/{cs,sk,en}.json` (same keys in all three).
- **Links**: page-model hrefs already contain the locale prefix. Links the theme builds itself
  go through `href("/search")` / `productHref(shop, slug)`; island fetches get
  `base={shop.base_path}`.
- **Price claims (Omnibus, A18)**: strikethrough, discount % and "lowest price in 30 days" only
  when the page model sends `reference_price` (+ `discount_percent`). Never compute a
  reduction from anything else.
- **Consent banner** is the platform component `@platform/storefront-sdk/consent-banner`.
  Place it, do not rebuild it. `[data-consent-settings]` on any button reopens it.
- **Performance** (§9.6, A26): LCP ≤ 2.0 s (fails), target 1.5 s (warns), TBT ≤ 150 ms, CLS ≤ 0.05, JS ≤ 30 kB gzip (home 35)
  including islands loaded by scrolling, ≤ 10 page-model calls per render, axe 0
  serious/critical. Practical rules:
  - one LCP image per page, passed to `Base` as `lcp` (preload + `<img>` from one `sizes`);
    everything else `loading="lazy"`;
  - `sizes` from `lib/images.ts`, matching the real slot (a loose value downloads a 2-4×
    heavier file); change the grid → change the `sizes` line;
  - one web font per preset, that of the headings, preloaded in `Base.astro` (without the preload
    it sits one round trip behind the LCP image and the lab LCP flips over budget); the
    Arial-matched "Figtree Fallback" keeps the swap from shifting layout;
  - prefer HTML/CSS (`<details>`, `popover`, `<dialog>`, `:has()`) over an island; an island
    that renders nothing on the server must use `client:idle` (or `client:load` when it
    handles input the user can hit straight away, like `FacetForm`), never `client:visible`;
  - UI most visitors never open loads on demand with a plain `import()` (see `MiniCart` →
    `CartDrawer`); not Solid's `lazy()`, which adds ~1 kB of runtime to every page, and no
    CSS import inside the lazy module (it would pull in Vite's preload runtime);
  - do not fetch page models per card (no N+1): what a card needs must be in the card model.
- **Accessibility** (WCAG 2.2 AA): one `h1` per page, landmarks (`header`, `nav` with labels,
  `main#main`, `footer`), visible focus (global `:focus-visible`), 44 px touch targets,
  `prefers-reduced-motion` respected globally, colour never the only signal (stock has words).

## Extension points

| Want to | Where |
|---|---|
| Rebrand (colours, fonts, radii) | `theme.tokens.json`; checkout follows automatically |
| A web font | `scripts/theme-font.py` makes the woff2, its licence and the CSS for `styles/fonts.css`; then the file in `lib/fonts.ts` and the family in `theme.tokens.json`; one web font per preset (LCP budget) |
| Another preset | `theme/presets.json` and its picture; steps in `docs/decisions/theme-presets.md` §4 |
| Header / navigation | `variants/header/`; the menu sheet is `components/NavDrawer.astro` |
| Home sections | `sections/<type>.astro`, one file per section type (the hero, categories and products pick their layout from `variants/home/`); the shop's data decides which sections show and in what order (`pages/index.astro` loops over them, `pages/pages/[slug].astro` does the same for a content page). The file names tell the platform which types the theme supports |
| The text of a content page | `sections/page_text.astro`. With this file the platform lets staff put other sections on content pages; without it a content page shows only its title and text |
| A new kind of section | a component in `sections/custom/` (see "Components"); no platform code |
| Card content | `variants/card/` (keep the stanza order; adjust `CARD_SIZES` if the grid changes) |
| Product page layout | `pages/p/[slug].astro`, its top in `variants/gallery/`; gallery width ↔ `GALLERY_SIZES` |
| Buttons / chips / surfaces | utilities `btn`, `btn-buy`, `btn-primary`, `btn-secondary`, `chip`, `surface`, `sheet` in `global.css` |
| Cross-sell | `RecommendationSlot` renders whatever `sf.recommendations(...)` returns (WP17) |
| An A/B code arm | keep both components and branch on `experimentArm(Astro.request, "<experiment name>")` from `@platform/storefront-sdk/server`; `null` renders control (SHOP-100) |

## Components

A component is a section the theme brings itself: `src/sections/custom/<key>.astro` draws it, `<key>.json` names it and
lists its settings. It shows up under "Add section" of the home page and of content pages, with a form made from the settings.
Every shop gets the ones in that folder: `banner`, `columns`, `comparison`, `gallery`, `logo-strip`, `newsletter`, `numbers`,
`opening-hours`, `questions`, `quotes`, `shop-the-look`, `steps`, `video`. Copy one to start.

```astro
---
import type { ComponentProps } from "theme:components";
type Props = ComponentProps<"logo-strip">;
const { id, settings, shop } = Astro.props;
---
```

`theme:components` holds types only. The build and `astro check` write them from the `.json` files to
`src/custom-sections.d.ts` (not in git), so a wrong name is a type error. After changing a `.json` file run
`pnpm check` once to refresh them for the editor.

`<key>.json` has `name`, `description` (optional), `category` (`banner`, `text`, `media`, `products`, `trust`, `contact`,
`other`) and `settings`. Names and labels are texts per language; `en` is required and stands in for a missing one.

| `type` | Its own fields | In the `.astro` file |
|---|---|---|
| `text` | `max` (≤ 200) | `string` |
| `multiline` | `max` (≤ 2000) | `string[]`, one per line, at most 20; empty when not set |
| `rich_text` | | `{ content_html }` for `Prose`, at most 5000 characters with its HTML |
| `image` | | `Image` for `imageAttrs()` |
| `url` | | `string`, with the locale prefix |
| `button` | | `Link` |
| `select` | `options` (2–12 of `value`, `label`), `default` | the value |
| `toggle` | `default` | `boolean` |
| `number` | `min`, `max`, `default` (whole) | `number` |
| `products` | `max` (≤ 8) | `ProductCard[]` that can be bought now |
| `category` | | `CategoryTile` |
| `list` | `max` (≤ 12), `item` (1–8 settings, no list) | an array of objects |

- Every setting has an `id` (`^[a-z][a-z0-9_]{0,31}$`, not two letters, not ending with `_html`) and a `label`. `"required": true` (not on
  `select`, `toggle`, `number`): without a value the section, or the item of a list, does not show. Any other setting can be `undefined`.
- At most 40 components, 24 settings each, 32 kB per `.json` file.
- `sections/component.astro` puts the component into a `<section>` with the distance to its neighbours. Start with
  `container-shop`, which takes the width of the preset there, and let short texts follow `var(--heading-align,start)`:
  the headings of some presets are centred. Build your own element ids from `id`, headings from `h2`.
- The checks show every component with all settings at their limits (the longest texts, full lists, heavy pictures) on
  home pages of their own and hold them to the budget. They fail when a component shows nothing, or leaves out a text, a product, a picture's description or an address, or when a button is not a link.
  Without a text, a picture, a line or a coloured shape counts as something; an empty box or an empty frame does not.
- Where a picture and a `url` stand together without a text, the picture is the link's only name: the form asks for its
  description and does not offer "Only decoration".
- `data-component` on that `<section>` is how the checks find a component; keep it.
- A new component of this theme needs a sample in `scripts/lib/component-samples.mjs`;
  `node scripts/component-pictures.mjs <key>` takes its picture for "Add section" from it. Themes that shops copied earlier
  get it through "Get the new sections", so it may use only files and utilities those themes have: `SectionHeading`,
  `ProductCard`, `Icon` with its present names, and the utilities of `global.css`.
- Renaming an `id` loses what shops filled in. A setting that a version does not know is not shown, but stays stored.

## Tokens (`theme.tokens.json`)

Validated by `@platform/theme-kit` (A6): three groups, keys `^[a-z][a-z0-9-]{0,31}$`.

| Group | Values | Used as |
|---|---|---|
| `colors` | `#rrggbb` or `oklch(L C H)` | `--color-<key>` → `bg-<key>`, `text-<key>`, … |
| `fonts` | family list, letters/digits/`,'" -` | `--font-<key>` → `font-<key>` |
| `radius` | `0`, `<n>rem`, `<n>px` | `--radius-<key>` → `rounded-<key>` |

Colour roles: `background` (page ground), `card` (product cards, header, sheets), `foreground`,
`muted` / `muted-foreground` / `subtle` (secondary surfaces and text), `border` (dividers),
`input` (borders of inputs, chips and secondary buttons, ≥ 3:1 on `card` and `muted`), `identity` /
`identity-ink` / `identity-wash` (chrome, links, focus, selection), `panel` /
`panel-foreground` / `panel-ink` / `panel-raised` / `panel-deep` (header, footer; `panel-ink` is the brightest text on them), `buy` / `buy-hover` (add to
cart and checkout only; the label turns white or black by itself to read on them), `stock-in`, `stock-low`, `sale` /
`sale-wash`, `rating` (stars, ≥ 3:1 on `card`, `muted` and `review-wash`), `review-wash` (review
cards), `guarantee-wash` (returns box). Keep text pairs at ≥ 4.5:1 (`identity-ink` on `card`,
`panel-foreground` on `panel`, `card` on `identity`). Dark chrome sets
`--focus-ring` to `panel-ink` so focus stays visible. A dark `background` turns the browser's own controls dark. A new token must also be listed in the
`@theme reference` block of `global.css` so Tailwind generates its utilities; the values there are
placeholders, all alike because Tailwind writes them beside every variable.

The checkout follows the same tokens: `background`, `foreground`, `card`, `muted`, `border`,
`input`, `muted-foreground`, `identity`, `identity-ink`, `identity-wash`, `buy`, `buy-hover`,
`sale` and `font-sans`. Check the
checkout pages after changing any of them.

## Checks

```bash
pnpm --filter @platform/theme-conversion check            # astro check (types)
node packages/theme-kit/src/cli.ts lint themes/conversion  # contract lint
make theme-build                                        # build, pack, publish locally
make perf                                               # Lighthouse + JS + axe budget
make e2e args=storefront                                # Playwright theme suite
```
