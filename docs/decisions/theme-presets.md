# Decision record: theme presets (SHOP-260, SHOP-268)

Status: accepted. Parent: SHOP-254. Builds on `theme-builder-sandbox.md` (versions, checks, previews),
`ai-theme-editing.md` (AI edits) and `themes/conversion/README.md` (the theme contract).
Code: `themes/conversion/src/{theme,variants}`, `packages/theme-kit/src/presets.ts`,
`crates/commerce/src/themes/presets.rs`, `apps/admin/src/components/theme/PresetGallery.tsx`.

A merchant can switch the storefront between ready-made themes and back without losing anything.
There is one theme codebase. A preset is a set of tokens plus one layout variant for each of five parts.

## 1. What real shops do

Nine Mobbin searches on 2026-12-26: fashion and electronics home, category and product pages, on web and
phone. What carries the sale, and what we take from it:

| Pattern | Seen at | Used in |
|---|---|---|
| One photo fills the first screen, the shop's name sits in the middle, the menu is quiet | [Gentle Monster, home](https://mobbin.com/screens/158b3b45-276f-412f-9182-bf6b6289d38f), [Nike, campaign](https://mobbin.com/screens/981d41c8-811a-406d-8947-11c16373ffd3) | header `centered`, home `editorial` |
| Filters open above the grid, so the photos keep the full width | [Gentle Monster, filter](https://mobbin.com/screens/9fb95562-5c99-419e-970f-77369bfe3b0f), [Klook, chips](https://mobbin.com/screens/f9b2baaf-30b5-4c8b-8531-848ad258a7e0) | listing `wide` |
| Filters stay open beside the grid, with the number of results next to the title | [Nike, best sellers](https://mobbin.com/screens/dde5a114-e063-4b49-ac3c-9f7f49bd3c09) | listing `sidebar`, `dense` |
| Name and price only under a photo; stock is mentioned when something is wrong with it | [Gentle Monster, grid](https://mobbin.com/screens/7f09f861-aa28-4c5b-b1dc-f5ebe6021081) | card `quiet` |
| Photos as large as the phone, one thin bar with the button and the price under them | [Zara, product](https://mobbin.com/screens/540aa042-9d7c-4bf6-b221-f4307315d546) | gallery `stack` |
| Upright thumbnails left of the photo, the choice of variant right of it | [Nike, product](https://mobbin.com/screens/f8fc32d2-b573-4a73-bedd-a730eff52e58) | gallery `rail` |
| Three columns: photo, facts, and a box with the price, delivery date and button. Rating under the name | [Amazon, product](https://mobbin.com/screens/fc20d04c-8ce2-4705-8e4e-2be4d26eb00b) | gallery `rail` |
| A long table of parameters with a line under each row | [Amazon, details](https://mobbin.com/screens/f08b92de-9e6a-4be0-8434-164d51a619fa) | gallery `rail` |
| Search takes the width of the header; on a phone it has its own row | [Amazon, home](https://mobbin.com/screens/fb53cc4c-f068-43c8-924f-e330fa566531), [Amazon, phone](https://mobbin.com/screens/e2c7635a-1ddc-484a-9ddd-4de230ba57cc) | header `search` |
| Results as rows on a phone: small photo left, name, rating and price right | [Yami](https://mobbin.com/screens/eca68e81-d652-4659-a0f7-f79f23ae2ec6), [eBay in Klarna](https://mobbin.com/screens/29b53ce2-dd12-4a4f-96fc-cf7054af006d) | card `facts`, listing `dense` |
| Price and button stay at the bottom of the phone, whatever the page shows | [talabat](https://mobbin.com/screens/8233702d-f7e2-4355-ab33-52c888cb3fba), [Swiggy](https://mobbin.com/screens/a60bc9d8-d2bb-4d3f-ac49-b8cc7ca2a64d) | every preset |

Seen for the trades of the later themes (SHOP-268), same day:

| Pattern | Seen at | Used in |
|---|---|---|
| Blush ground, one round frame, little text around the product | [Glossier](https://mobbin.com/sites/sections/a53f80e9-e6b1-407d-b7b9-ecf565f96e30), [Hims, skin care](https://mobbin.com/screens/502a37d5-2047-439a-893b-60190dde51e4) | Rosa |
| Price first, name after it, five to seven goods in a row, round category pictures | [DoorDash, produce](https://mobbin.com/screens/aac80df9-0dfc-436c-bfe9-4d7724e2ac6b), [Instacart](https://mobbin.com/screens/4e273b8c-f9ef-4dd1-bd6d-61ba55e0d09a), [HelloFresh](https://mobbin.com/screens/e5ce638d-02ba-47b2-aa39-48fae01a6c0c) | card `tag`, Trh |
| The room fills the screen, a small label with the link lies on it | [Urban Outfitters, home](https://mobbin.com/screens/d7c15651-4f21-49e1-bbf5-26aa046140a4), [Waka Waka, chairs](https://mobbin.com/sites/sections/44dd154c-2490-4622-9940-fcbccf9d2cd4) | home `poster`, Drevo |
| One campaign photo fills the screen, the words stand on solid labels at its lower left | [adidas, home](https://mobbin.com/screens/4e1e3859-915e-4f14-818b-9acdbcd40adc), [Nike, home](https://mobbin.com/screens/079db756-39dc-4b61-96e8-b794b80ce47b), [lululemon, home](https://mobbin.com/screens/984e580f-04df-49ce-81b3-4856c0796842) | home `poster`, Štart |
| Children's goods on tiles of several bright colours, a coloured banner with a big photo | [Blinkit, kids](https://mobbin.com/screens/6d6daf65-f660-45ee-9784-24a23cbc9d11), [Selfridges, kids](https://mobbin.com/screens/de3a680b-e8ee-41ce-8a2c-22e3ea151980), [Target, toys](https://mobbin.com/screens/c91836ae-d55e-43ca-9bda-56164779482c) | Škôlka |
| A dark page with light product photos, the specs listed beside or under them | [Oura, specifications](https://mobbin.com/sites/sections/9db806a4-abfc-4190-acc1-bc23cea12a01), [Shopify Supply](https://mobbin.com/sites/sections/09182990-8de0-47ae-b4ce-4b6bc70862a9) | Volt |
| Fine goods on a near black ground, a quiet serif, much space around each piece | [In Common With](https://mobbin.com/sites/sections/ccb238a7-2d59-4b67-8225-5db269bcbd0b), [Oura, rings](https://mobbin.com/sites/sections/1d4e7f70-0eba-45bd-88d6-7a73aedc5732) | Klenot |

Not taken: countdowns, "bought recently", sponsored rows, and anything that needs a fact the shop did not
give. No name, logo, photo or text of these shops is used.

## 2. How a switch works

```text
src/theme/presets.json   the list: key, name, for whom, variants, style, tokens
src/theme/active.json    the chosen one: preset, variants, style, overrides
theme.tokens.json        the colours, fonts and corners in use
src/variants/<part>/     header · card · gallery · home · listing
public/presets/<key>.webp   the picture in the admin

admin ─ POST /admin/v1/themes/revisions/preset {preset} ─► the LIVE version's source
        + the preset's variants + its tokens under the shop's own values
        ─► a normal version (change = preset) ─► build, checks, preview ─► publish ─► rollback
```

- **The shop's source is changed, not replaced.** Everything the AI or an upload changed stays in it.
  Texts, home sections, menus and products are not part of a theme, so a switch cannot touch them.
- **The build reads the chosen values only.** `lib/theme.ts` imports `active.json`; the list never
  reaches a page. The component of a part picks its variant while the page is rendered, so islands of
  other variants are not loaded. The stylesheet is made without the files of the other variants and
  the fonts that only other presets use (`packages/theme-kit/src/vite.ts`): 11 kB (gzip) for Základ, 13 kB
  with the classes of three themes, and more with every theme to come. A font that no preset names is the
  shop's own and always stays.
- **Layout belongs in the variant file.** Classes that only one layout needs in a shared component
  would be in every theme's stylesheet, so the variant passes them in (`FacetLook`, the listing's grid).
- **Own colours, fonts and corners** are the values that differ from the preset's. They are kept by name
  in `overrides`, so a value that equals the next preset's by chance is still the shop's on the way back.
  A merchant who sets a value to the preset's own chose the preset's: the older own value is gone.
- **An own colour that would be hard to read** beside the new ones (the same pairs as the look editor
  checks) is not used in that version. The admin names it before publishing, and it returns with the old
  preset, unless the merchant chose another colour in its place since. `left_out` in `active.json` keeps
  the difference between "did not fit" and "was set back".
- **An AI edit that the new theme cannot show** touched a variant that the preset does not use, for
  example a phone number in the `bar` header. The admin names the request before publishing. The code
  stays. Its functional check is kept as `<name>.spec.ts.off`, because it would fail, and runs again when
  the variant is back. Edits of shared files need nothing: their checks run as always and still have to
  pass. The requests of one conversation are told apart by the versions between them. Without one of
  those, every request of the conversation is named.
- **A colour is judged only against the colours it meets in the shown theme.** The pairs of every theme are
  checked everywhere; text on the sale tint only in Trh, on the coloured tiles only in Škôlka (`ONLY_IN` in
  `look.rs`). The shown theme is the last preset in the line of versions, so an AI edit or an upload keeps it.
- **A preset is made from the version that was live then.** When something else was published since, its
  first publishing is refused (`preset_outdated`), also as the winner of an A/B test, and the admin offers
  to prepare it again from the live version. A version that was live before can always come back.
- **Going back** is one step twice over: publish the previous version again, or choose the old preset.
- **"Go back to the standard theme"** takes the latest default source with its own preset and only the
  values the shop chose itself.
- A shop that publishes a preset has its own version and stops following new default themes, like after
  any other change of its theme (A30). Going back to a default version follows them again.
- A theme from before the presets has no `presets.json`, so its gallery is not shown and its own files
  under `src/theme/` are left alone.

Known limits:

- A request that changed both a part the preset hides and one it shows has its checks parked together.
- Two AI edits that name their check file the same, one made before a switch and one after it, share it:
  the later file wins on the way back.

The AI editor sees only the variants in use: the file list leaves out the others, the gallery's pictures,
the font licences and the two files in `src/theme/`, which it cannot write. The list goes along with every call,
so each file a new theme adds costs tokens in every edit (`the_same_work_costs_fewer_tokens_than_before`).

## 3. The ten presets

Each is a combination of the same variants. No two rows have the same five variants (tested). What sets themes with a shared variant apart is in `style`: the
shape of the photos, the side the text stands on, the weight of the headings.

| Preset | For | Header | Card | Gallery | Home | Listing | Colours and corners | Font |
|---|---|---|---|---|---|---|---|---|
| Základ | any shop | bar | price | strip | panels | sidebar | white, ink, cobalt button; soft | Figtree |
| Ateliér | fashion, accessories, home | centered | quiet | stack | editorial | wide | white, mist, bottle green; square | Atelier Display, text in the system font |
| Dielňa | tools, electronics, parts | search | facts | rail | shelves | dense | light grey, petrol, signal yellow button; 4 px | Sofia Sans Semi Condensed |
| Rosa | cosmetics, health | centered | quiet | strip | panels | sidebar | blush, plum, raspberry button; very round | Fraunces at its softest, text in the system font |
| Trh | food, drinks | search | **tag** | strip | shelves | sidebar | warm white, leaf green; round | Bricolage Grotesque |
| Drevo | furniture, home | centered | quiet | stack | **poster** | wide | birch, walnut; 2 px | Hanken Grotesk |
| Štart | sport, outdoor | bar | price | stack | **poster** | wide | white, black, flame button; square | Archivo, its widest cut; text in the system font |
| Škôlka | children, toys | bar | price | strip | shelves | sidebar | sky, sun yellow; very round | Nunito, extra bold; text in the system font |
| Volt | electronics, gaming | search | facts | rail | panels | dense | near black, white buttons, ice blue money button; 8 px | Sora, semibold; text in the system font |
| Klenot | jewellery, gifts | centered | quiet | rail | editorial | wide | pine, ivory buttons, champagne money button; square | Cormorant Garamond, semibold; text in the system font |

### Ateliér: the photo leads

For fashion, accessories and things for the home, where the photo sells.

- **First screen.** The shop's name in the middle, icons beside it, one promise in a thin green line
  above. Phone: the photo from edge to edge, the text under it. Computer: two halves, photo left.
- **Picture and text.** The same halves as the first screen, the photo on the side the shop chose.
- **Listing.** Photos 3:4 with a hairline between them, no sidebar. Filters open above the grid.
- **Card.** Name, price, colours. Stock only when it is low or gone. The reduction, the old price and the
  30-day lowest price stay.
- **Product.** All photos under each other on a computer, a swipe strip from edge to edge on a phone. The
  price, choice and button keep their place while the photos pass; a column taller than the window stops at
  its lower edge, so the button can be reached. Choosing a colour puts its photo where the customer is looking.
- **Colours.** `#ffffff` ground, `#eceeea` photo mat, `#16201b` text, `#1f5140` money button, `#a92c22`
  reduction. Corners 0.
- **Type.** Atelier Display (Marcellus, renamed because a subset may not keep a reserved name) for
  headings and the shop's name. Text and prices use the font of the device.

### Dielňa: the facts lead

For tools, parts and electronics, where people compare.

- **First screen.** Search across the header, on a phone in its own row. A low banner, tight categories
  and a row of products with the photo beside the facts, so on the demo shop a product with its price is
  on the first screen (390 x 844 and 1440 x 900). In a section with a picture the text comes first on a phone.
- **Listing.** Every filter open in a narrow sidebar, four products in a row. On a phone, from 320 px,
  rows: photo left, name, stock and price right.
- **Card.** A bordered box, square photo, name, brand, stock, price on one line across the row. The name
  is never cut: for tools its end carries the size.
- **Product.** Photo with upright thumbnails, then the name with rating and the main parameters, then a
  box with price, delivery and button. On a phone the name and rating come before the photo.
- **Colours.** `#f1f3f4` ground, white boxes, `#0f3a4b` petrol chrome, `#ffc21a` button with a black
  label, `#bd1f1f` reduction. Corners 3 to 8 px.
- **Type.** Sofia Sans Semi Condensed, one variable file without its kerning table (23.5 kB with its licence), so long names
  and parameters fit.

### Rosa: gentle and round

For cosmetics, drugstores and health, where a soft look and trust decide. The combination of the plan. It
shares the home sections with Základ, so the shapes carry the difference: the first photo stands in an arch
on a blush panel with the text centred beside it, small categories are circles in the middle of the page,
section headings and the text of the cards are centred. Plum is the chrome, raspberry only the money button.
Fraunces is set with its corners fully soft and cut for sizes from 20 px, so short headings keep their spaces.

### Trh: a shelf with price labels

For food, drinks and farm shops. The plan had the `price` card. Food is compared by the kilogram, and the
other cards show that price as the smallest line, so Trh has a new card, `tag`: a square photo, under it a
label like the one on a shelf with the price, the price per kilogram or litre in bold and, on a reduction,
the old and the 30-day lowest price on a warm ground. Then the name, whole. The unit price is shown when the
product has one, nothing is made up. Five goods in a row on the home page and four in a listing, two on a
phone. The banner is light green with dark text, so it does not read as Dielňa's.

### Drevo: one piece, one large photo

For furniture, homeware and craft. The plan had `panels`; a piece of furniture needs the room around it, so
Drevo has the new home sections `poster`: the first photo fills the width of the window, and a plain label
with the name and the button lies on its lower corner (on a phone over its lower edge). Categories are photos
with their name on them, in a picture with text the text overlaps the photo. Text never lies on a photo
without a ground, so it reads on any picture. Photos of products are landscape (6:5), as furniture is.
Headings are of medium weight. The buy button is a warmer brown than the walnut chrome.

### Štart: one photo, one loud word

For sport, outdoor and gear. The plan had `editorial`, which would read as Ateliér in capitals. Sport shops
lead with a campaign photo and set the words on it, so Štart shares the home sections `poster` with Drevo.
The label is what differs: here each line of the title has its own white strip, in wide capitals, and the
button is flame with black text. Headings carry a thick black rule, the trust line is black, corners are
square. Names of products keep the letters the shop typed: capitals would change units such as `kg` and `mAh`.

### Škôlka: big shapes and several colours

For toys, children's clothes and baby gear. The combination of the plan. It has the home sections of Dielňa
and Trh and looks like neither: a sun yellow banner with the photo in a round frame, categories on tiles that
take turns in pink, green and yellow, goods on white cards on a sky ground. The plan named Baloo 2, which
draws `ľ` and `ť` with a loose apostrophe. Nunito has the right letters. An age or a size on the card would
help here, but a card has no such data today; both are in the filters when the shop has them as parameters.

### Volt: light photos on a dark page

For electronics, gaming gear and accessories. The combination of the plan: search and compact cards of
Dielňa for people who compare, the large panels of Základ for the first screen. Buttons that lead on are
white, ice blue is the money button alone. Photos lie on a white mat, so one with a white ground fills its
box without an edge.

### Klenot: a dark display case

For jewellery, watches and gifts. The combination of the plan. Next to Ateliér, which has the same first
screen, the photo stands on the right and the text sits in a fine frame like the lid of a box. Photos are
square, names and prices centred under them. On the product page the parameters (metal, stone, size) stand
beside the photo. Champagne is the money button alone, other buttons are ivory.

### What a dark theme needs

- **`panel-ink`**, one more colour: headings, icons and the focus ring on dark chrome. They used `card`, which
  a dark theme turns dark. In the light themes it has the value of `card`, so nothing changed there. A shop
  whose theme is older has no such colour, and the contrast rules keep checking `card` for it. When that shop
  gets a newer theme, its saved look takes its own `card` for `panel-ink`, so its footer stays as it was. A
  reset or a copy of the standard theme always has every value of the new source.
- **`color-scheme`** follows the `background` (`tokensToCss`): fields, lists, scrollbars and what the browser
  fills in are dark on a dark ground, in the shop, in the checkout, and when a merchant changes the colour.
- **Photos** keep a light mat (`photo-mat`), so a dark product on a transparent ground can be seen.
- **Hover** of a light button may not turn it dark: `primary-hover`.
- **Checkout.** Labels of its buttons use `card` instead of white. The card form of Stripe takes its `night`
  look on a dark page. The QR code of a bank transfer keeps its white ground.
- **Mail is light also for a dark shop**, with the shop's `panel` colour on its buttons. Mail apps recolour
  dark mail each in their own way, and links without a colour of their own are blue on any ground.

## 4. Adding a preset

1. A new entry in `src/theme/presets.json`: texts in cs, sk and en, five variants, `style`, tokens.
   `style` holds CSS variables that the variants read with today's look as the fallback: `card-ratio`,
   `card-align`, `hero-align`, `heading-align`, `heading-weight`, `tile-radius` and the like.
2. A font, if it needs one: `scripts/theme-font.py` (`--axes SOFT=100,opsz=40` for a font with more of
   them) makes the woff2 with the whole licence in its
   metadata (OFL, condition 2: 1.5 kB per font) and prints its CSS for
   `styles/fonts.css`, which the checkout loads too; the file goes into `lib/fonts.ts`. The script checks
   the open licence, the reserved name, and the Czech and Slovak letters.
3. A picture: `scripts/theme-picture.mjs <key> <shop url>`, taken from a shop that shows the preset.
4. A new variant only when no existing one fits: a file in `src/variants/<part>/`, its name in
   `lib/theme.ts` and in the component of the part, its slot widths in `lib/images.ts`.

**Speed of a new home layout.** A version is measured on a home page with every section at its limits
(`theme-builder-sandbox.md` §3), where each photo weighs 59 kB. Measured there on 2026-12-26:

- One web font per preset. Ateliér with a second one (Figtree for text) had an LCP of 1952 ms, without it 1804.
- Chrome fetches lazy photos down to about 3000 px below the screen, and each one costs up to 150 ms. A
  compact layout brings more of them close: Dielňa began at 2103 ms with five and now has four.
- Markup counts too. The swipe photos of a card are in the page five times over: with them in its rows and
  grid Trh took 1952 to 2102 ms, without them 1803. Štart and Škôlka went from 2103 to 1803 the same way: a
  page over about 30.5 kB (gzip) needs one more round trip. The homes `shelves` and `poster` leave them out of
  their small cards, and so does `panels` with the `quiet` card (Rosa). Drevo's
  small cards keep them: each hidden photo has its own long addresses, which gzip cannot shorten. The 160 px
  version of a card's photo is no longer listed (only the `facts` card is that small), which made every home
  page about 2 kB lighter and took Drevo with its swipe from 1952 to 1804 ms.
- **Measure Základ after a change for another theme.** Every class of a card is in the page once per card. Three
  values of `style` written as classes made Základ 1 kB heavier and took it from 1803 to 2103 ms. As two
  classes in `global.css` (`card-box`, `card-body`) they cost nothing.
- Rosa took 1803 to 2103 ms with the kerning table of its font and 1802 without it (1 kB less).
- Klenot began at 2105 ms. Its headings are small, so the sections were short and a fourth heavy photo came
  within Chrome's reach: more room between sections on a phone (`section-gap`) keeps it out. The ligatures of
  its font cost 2.6 kB (`theme-font.py --no-ligatures`). The rest was the stylesheet: at 12.25 kB (gzip) it
  needs one more round trip than at 12.1. Values of `style` that belong together now share one class, and
  the colours in `@theme reference` are one placeholder, because Tailwind writes them beside every variable
  (0.14 kB in every theme).
- The ready-made components (SHOP-296) first made the stylesheet bigger. That alone took Dielňa from
  1803 to 1955 ms, with two of five runs over the limit. The room came from rules nobody used: the fonts of other
  presets, `backdrop-blur-sm` and `tabular-nums` (each brings a family of Tailwind variables; the property written
  directly costs a tenth), and `filter`, which Tailwind made from the word in the code. Measure Dielňa after
  anything that adds a class: `.filter()` in a script counts too.
- `content-visibility: auto` on the photos of a text with a picture brought every theme to 1353 ms, but a
  photo then loads only when its box is already on the screen. A visitor on a slow phone would scroll into
  an empty box, so it is not used.

| Home page, sections at their limits | LCP (median, limit 2000) |
|---|---|
| Základ, before and after this change | 1802 ms |
| Ateliér | 1653 ms |
| Dielňa | 1803 ms (1354 to 1804 over 8 runs) |
| Rosa | 1807 ms (over 5 runs) |
| Trh | 1803 ms (1353 to 1877 over 5 runs) |
| Drevo | 1804 ms (1505 to 1807 over 7 runs) |
| Štart | 1803 ms |
| Škôlka | 1802 ms |
| Volt | 1802 ms (1354 to 1806 over 9 runs) |
| Klenot | 1653 ms (1652 to 1953 over 5 runs) |

No API, admin, database or checkout change. `theme-kit lint` refuses a preset without its variant, picture
or text; a Rust test checks the contrast of every entry; `theme-kit preset <dir> <key>` chooses one for a
local build and `scripts/theme-gates.sh`.
