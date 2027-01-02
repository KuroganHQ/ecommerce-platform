# Admin design system: "Pult"

The admin is the shop's counter: what waits for the merchant lies on top, everything else is one step
away. White cards on a cool blue-grey ground, one ultramarine action, large quiet controls. The stack is
SolidJS + Kobalte + Tailwind 4. Sources of truth: `packages/config/tailwind/theme.css` (tokens) and
`packages/ui/src` (components, all exported from `@platform/ui`). Build pages from this doc and that
source only.

## The four colours that mean something

| Colour | Tone | Means |
|---|---|---|
| Yellow | `turn` | The merchant has to do something. Used for nothing else: not for decoration, not for caution. |
| Orange | `warning` | Careful: test mode, not verified, sold out, unpaid. Nothing waits for the merchant right now. |
| Green / red | `success` / `error` | Done / broken. |
| Ultramarine | `info`, `bg-primary`, links | The primary action, links, focus, the chosen item, work in progress. |

Ask "does this disappear once the merchant acts on it?" Yes is `turn`; an order to ship, a review to
approve, a DNS record to add. No is `warning`. A return is yellow
only once its goods or a proof of dispatch are here (`returnTone`); until then the customer is on turn. The same yellow counts the waiting work in the menu and
frames the to-do block on Home.

## Where an order is

`lib/order-journey.ts` holds one table of the states of an order: which of the four steps is in progress and who is
on turn. `Journey` (list rows) and `JourneyPanel` (order page) in `components/order/Journey.tsx` draw it, with one
sentence that says the same without colour. Never show the order, payment and parcel status as separate badges.

- The steps follow the order: "paid" first, or "accepted" first and "paid" last with cash on delivery; "ready" and
  "picked up" with personal pickup.
- Goods handed over in person have their own words for the same steps (`handover` in the texts, chosen by `stepKey`,
  `shipmentKey` and `eventKey` in `lib/orders.ts`). A carrier's pickup point is a shipment.
- Yellow is the merchant's turn, blue waits for somebody else, green is done, red is a problem.
- A cancelled, returned or refunded order, a return, a refund on its way, a payment problem and an erased customer have
  no steps, only sentences, the most urgent first. Goods and money each have their own sentence: a refund says nothing
  about where the parcel is. A new state is one row of the table and one text in `journey.said`.

## What an A/B test says

`lib/verdict.ts` holds one table of the states of a test: the colour, the next step and which version may be named as the
better one. The server decides (`readout.state`, `stop_reason`); the table only says it, with one title and one sentence in
`experiments.verdict`. A state in which the server names no winner has no `better`, so nothing on the page hints at one.
`ResultPanel` (`components/experiment/Result.tsx`) draws it: `VersionPair` with both versions as pictures, the share of
buyers under each, the sentence and one button; every other action is in the card's "more" menu. The numbers behind the
decision are in `Details`, closed. A new state is one row and one pair of texts.

A finished test is history: it speaks in the past, and a version has a picture only when that very version can still be
shown (a version of the theme, or a home page that is still the draft), never today's shop in its place. A stop by the
guardrail (`harm`) is a precaution, not a result, unless the server names A as the winner. `testName` gives every test a
name of its own: the changed text, the version of the theme, or the date.

## Bringing the old look back

`packages/config/tailwind/theme-pajamas.css` keeps the previous colours, fonts, type and sizes. Change
this one line in `apps/admin/src/styles.css`:

```css
@import "@platform/config/tailwind/theme-pajamas.css"; /* was: theme.css */
```

The component shapes and Lucide icons stay. A new token goes into both files, or the backup loses
that colour. Its guide is [pajamas-backup.md](pajamas-backup.md).

## Tokens (Tailwind classes)

| Class | Use |
|---|---|
| `bg-ground` | the page, the menu, sticky save bars |
| `bg-background` | cards |
| `bg-subtle` | wash inside a card: hovered rows, table captions, disabled controls, quiet boxes |
| `bg-card` | raised: menus, dialogs |
| `bg-muted` | hover wash (translucent), never a resting surface |
| `bg-selected` | the chosen row of a list |
| `bg-nav-current` / `bg-track` | the open page in the menu and the chosen segment / what the segment sits on |
| `text-heading` / `text-foreground` | headings + strong text / body text |
| `text-muted-foreground` / `text-faint-foreground` | secondary text, labels / metadata, placeholders |
| `border-border` / `border-border-strong` / `border-input` | dividers, cards / default buttons / control outline (3:1) |
| `bg-primary text-primary-foreground` | the one primary action, checked controls |
| `text-accent-700` (`linkClass`) | links; `accent-600` = focus and the highlighted bar; `bg-chart-bar` = other bars |
| `bg-turn text-turn-foreground`, `bg-turn-50 text-turn-700` | waiting for the merchant: solid / quiet |
| `{success,warning,error,info}-{50,200,600,700}` | 50 = alert fill, 200 = border, 600 = icon/solid fill, 700 = text on 50 |
| `bg-(--badge-X-bg) text-(--badge-X-fg)` | badges only (use `<Badge>`) |
| `figures` | tabular numbers in columns; leave it off single large figures |
| `font-mono` | codes/IDs/SKUs/JSON (the system's monospace) |

Type: Onest, self-hosted, two files (Latin, and Latin Extended for Czech and Slovak). Body `text-sm`
(15px), metadata `text-xs` (13px), card titles `text-base` (17px), dialog titles `text-lg` (20px), figures
`text-xl` (22px), page title `text-2xl` (29px bold, `PageHeading`). Radii: `rounded-sm` 6px chips,
`rounded-md` 10px controls, `rounded-lg` 14px cards, alerts and menus, `rounded-xl` 22px dialogs. Sizes:
`h-control` 40px, `h-control-sm` 32px, both 44px on a phone; `h-row` 52px.

Contrast: every text at least 4.5:1 on its surface, outlines and icons 3:1, in both modes.
`packages/config/tailwind/theme.test.ts` computes every pair; add a pair when you add a token.

Rules: never use Tailwind `dark:` (it follows the OS, not our `.dark` class); every colour
comes from a token so both modes work. No colour transitions (axe samples mid-fade). No raw
hex or `oklch` in pages.

## Words or an icon

- The main action of a page keeps its words, with a `plus` when it makes something new.
- An action that repeats in every row, or that everybody knows (copy, edit, close, history, move, remove), is an
  `iconOnly` tertiary button. Two or more actions in a row go into its "more" menu.
- An action that costs something or that a person meets rarely keeps its words beside the icon ("Disconnect").
- Icons come from `Icon`, never from a character such as an arrow or a bullet.
- The pointer cursor comes from `apps/admin/src/styles.css` for every enabled control; do not set it per page.

## Components (`@platform/ui`)

| Component | When |
|---|---|
| `Button` `variant` default/confirm/danger, `category` primary/secondary/tertiary, `size` small/medium, `icon`, `iconOnly`, `loading`, `selected`, `block` | One `confirm` per view (the main action). `danger` only for destructive. `category="tertiary"` for low-emphasis/inline and icon buttons. `iconOnly` needs an `aria-label`, which is also its tooltip. `buttonClass({...})` styles router links. |
| `ButtonGroup` | 2-4 related buttons joined; with `selected` it is a toggle set. |
| `Badge` `tone`, `icon` | Status pill. turn = waits for the merchant, success = done/active, warning = caution, error = failed, info = in progress, neutral = draft/inactive. Not clickable. |
| `Alert` `tone`, `title`, `actions`, `onDismiss`+`dismissLabel`, `live` | Inline message about the page/section. Plain container by default; `error` is always `role=alert`; set `live` when it appears as the result of an action (warning and turn -> `alert`, others -> `status`). Replaces coloured `<p>` boxes. |
| `Card` `title`, `count`, `countIcon`, `description`, `actions`, `footer`, `padding="none"`, `id`, `labelledBy`, `aria-label` | Every grouped block: white, without a header band. Tables go in `padding="none"`. `labelledBy="x"` makes it a region named by its title (the h2 gets id `x`); `aria-label` names it explicitly (a table inside can reuse the id: `aria-labelledby="x"`). Never wrap a Card in another `<section>`. The body stretches when the card is a full-height grid cell. |
| `PageHeading` (admin `PageHeader` wraps it + `back`) | Once per page: h1, description, page actions. |
| `Breadcrumb` | Shell only (derived from the nav), above the title of a page inside a section. A record page has its `back` link instead. |
| `TextField` (`multiline` = textarea), `SelectField` (native), `Checkbox`, `Radio`, `Toggle`, `SearchBox`, `FormGroup` + `describedBy` | Labels above controls, bold. Help text under the control; `error` replaces it. Radio for 2-5 exclusive options, select for more. Toggle only for settings that apply immediately; Checkbox inside forms with a Save button. `SearchBox` for list filters (its `clearLabel` must differ from any "Clear filters" button). `FormGroup` wraps raw inputs/pickers. |
| `FieldGroup` | Titled section inside a long form (fieldset + legend). |
| `FilterBar` `fields`, `viewFields`, `search`, `actions`, `summary`, `aside`, `busy`, `FilterOptions` | The two rows above a list. First: the search, "Add filter" and what can be done with the whole list (export). Second, always there: the count, a chip for each filter that is on, and "Save view". Whatever comes and goes sits in the second row, so choosing a filter moves nothing. A chip opens the panel on its own filter; a filter that the chosen view sets has no chip. `FilterOptions` = any number of values; radios or a small form for the rest. |
| `SegmentedControl` | Switch between 2-5 views/filters of the same data. |
| `Menu` (`items` with `icon`, `danger`, `separatorBefore`; `header`) | Disclosure dropdown of actions (row "more" menus, account menu). |
| `RowMenu`, `RowButton`, `rowTitleClass`, `SelectAll` (admin `components/Row.tsx`) | List rows: the "more" menu named after its row; the checkbox of the column names; a title that opens a dialog, or a link, and makes the whole `relative` row clickable. |
| `Dialog` (`closeLabel` adds the X, `hideTitle`, `placement="top"`), `ConfirmDialog`, `Drawer` | Modal for focused tasks; footer = cancel then confirm/danger. Drawer = side panel / mobile nav. |
| `Tabs` (`count`, `panel`) | Sibling views of one object; the chosen one is a dark pill. `panel` is one content for all tabs, kept when the tab changes: use it when the tabs filter one list. |
| `showToast` / `ToastRegion` | Short confirmation after an action (bottom-left). Errors persist. |
| `EmptyState` (`icon`), `ErrorState`, `PermissionDenied`, `LoadingState`, `Skeleton`, `Spinner`, `ProgressBar` | Empty = title + one sentence + one action. Prefer `Skeleton` for layout-shaped loads. |
| `Collapse` `open`, `onToggle(open)` | Optional detail (replaces raw `<details>`); `onToggle` for lazy bodies. |
| `Avatar` | Shop/user identity (decorative). |
| `Table` (`stickyNames`), `tdClass`, `Th`, `ScrollX` | Every table. When it is wider than its place, its scrollbar stays at the bottom of the window, so a mouse reaches the last column without going to the end of the list. `stickyNames` keeps the column names at the top of the window while the table fits. A parent with rounded corners uses `overflow-clip`, never `overflow-hidden` or `overflow-x-auto`. `ScrollX` does the same for other wide content. A plain `<table class={tableClass}>` is only for a box with its own height limit. |
| `Icon name=` | Lucide icons (ISC); decorative unless `label`. Add one with an import and an entry in `icon.tsx`. |

`@platform/ui` is admin-only. The checkout is a shop-branded storefront:
it keeps its own small form primitives in `apps/checkout/src/ui.tsx`, styled by the shop's
tokens (`apps/checkout/src/styles/global.css`), so admin restyles never reach it.

Deliberately not built (no admin use yet): numbered Pagination (lists use "Load more"),
sortable headers, Popover, removable Token/Label, Combobox, tier badge. Add them to
`packages/ui` when a page needs one, on Kobalte.

## Page recipes

**List page** (reference: `apps/admin/src/pages/Products.tsx`)
1. `PageHeader title actions={<A class={buttonClass({ variant: "confirm" })}>New</A>}`.
2. A `FilterBar` whose fields live in the address, with a `SearchBox` (`useSearchText`) in `search`, the export
   (`ExportButton` with `createListExport`) in `actions` and the total in `summary`. The export holds the filtered
   rows, or the selected ones among them (Products and Inventory send the filter together with the ids). The query has
   `placeholderData: keepRowsOfSameShop`, so its rows stay on the page while a filter loads the next ones (`busy` shows it).
   A list with a `FilterBar` lets each person keep filters as a tab: `ViewButton`, `ViewDialogs` and `useSavedViews`
   (`components/SavedViews.tsx`) with the name of the list (reference: `pages/Orders.tsx`).
   A list without bulk actions gets all of this from `FilteredList` (reference: `pages/Customers.tsx`): pass the
   fields, the table and the request for the file. `views` are tabs everybody has (reference: `pages/Withdrawals.tsx`),
   `cards` is for rows that bring their own cards (`pages/PaymentExceptions.tsx`). Build fields from `components/filter-fields.tsx` (days, amount in
   one currency, numbers, options, one of two) and read the address with `reader` (`lib/filter-params.ts`).
3. `QueryState`, then `EmptyState icon=...` (no data / no matches) or
   `Card padding="none" footer={Load more}` holding the table. Row title = `font-semibold
   text-heading` link, never blue; codes `font-mono text-xs`; numbers `figures text-right`; status `Badge`.
4. On a phone at most three columns: the others are `hidden @2xl:table-cell` (`main` is the
   container) and what matters repeats as a second line under the name with `@2xl:hidden`. Row
   actions go into one `Menu`; bulk buttons appear only after something is selected, in a bar
   that stays at the bottom of the view.

**Detail page** (reference: `pages/OrderDetail.tsx`)
1. `PageHeader`: the title names the record, `actions` holds a "More actions" `Menu`. Below it the state
   and the one `confirm` button for the next step, in words (`JourneyPanel` with `NextStep`). A record
   without steps starts its `description` with the state badges and has the button beside the menu.
2. `div.grid.gap-4.@4xl:grid-cols-[minmax(0,1fr)_20rem]`: main column of `Card`s
   (tables `padding="none"`), right `<aside>` of attribute cards (contact, addresses, meta).
   The aside spans both rows, so on a phone it stands between the cards and the timeline.
3. Cards without content are left out. Rare detail goes into a `Collapse`.
4. Attribute lists: `dl.grid.grid-cols-2.gap-x-4.gap-y-2 [&_dt]:text-muted-foreground`.

**Settings form** (reference: `pages/TaxProfile.tsx`)
`form.flex.max-w-2xl.flex-col.gap-6`: status `Alert`s first, `fieldset.flex.flex-col.gap-5`
of fields (grids `gap-5`), radios in a `fieldset` with `legend class={labelClass}`, error as
`Alert tone="error"`, `SaveBar` (`components/SaveBar.tsx`) with one confirm Save: it stays in view, so it
goes after a `Card`, never into one (a card clips it).
Long settings: one `FieldGroup` (or `Card`) per topic.

**Settings rows** (reference: `pages/PaymentMethods.tsx`): one `Card padding="none"` with a
`ul.divide-y` when a page holds several things that are each on, off or connected. Each row has the
name, a state `Badge`, a `Toggle` that saves at once (or the one button that is the next step) and
one plain sentence; its form sits below in a `Collapse` whose summary says what it does ("Change the
account"). Read the rows with a keyed `For` outside `QueryState`, so a save does not close them.

**Editor page** (product/content editors): `PageHeader back`; same two-column grid as the
detail page with the form `Card`s in the main column and status/visibility/media cards in the
aside; one Save in a sticky form footer after the fields (keyboard users reach it by tabbing
forward; e2e relies on it), destructive actions in a "More actions" `Menu` beside the title. Most
used parts first; rare ones are a `Collapse` with a one-line summary that opens by itself when a
refused save complains about it (reference: `pages/ProductEditor.tsx`).

**Conversation beside a preview** (reference: `pages/ThemeChat.tsx`): from `@4xl` a column of 25rem with
the thread, the decision and the box to write in, and the preview in the rest of the height; on a phone a
`SegmentedControl` switches between the two. What waits for the merchant is one yellow `Alert` above the box
with one `confirm` button; it stays in view, on a phone in both tabs. The answer to a wish says what changes
as before and after, or as a short list. Work in progress is a list of a few steps, never a log. A problem is
one sentence and one button.

## What the plan allows

The server checks every limit and refuses with `plan_limit_reached` or `plan_feature_missing`. `errorMessage` turns both
into a sentence with the numbers and the plan that has room, and `shop_closed` into one that says the shop is closed, so a page shows `<ErrorText error={...} />`
(`components/Plan.tsx`), which adds the link to the plans for the owner and the words "ask the owner" for the rest;
`PlanWay` is the link alone, for an `ErrorState`. Nothing disappears from the menu because of the plan: a page whose
feature the plan lacks says so at the top with `<PlanLacks feature="..." />`. The line above every page in the last week
of the trial, in the grace period and when closed is `PlanNotice` in the shell.

## Before you finish a page

- [ ] Every accessible name, role, label and visible text the e2e suite uses is still there (search
  `e2e/admin/*.spec.ts` for the page's strings first). Keep native `<select>` (tests call `selectOption`).
- [ ] New UI strings are in `apps/admin/src/i18n/{en,cs,sk}.ts` (typed; all three), in plain words.
- [ ] A bar that sticks to the bottom uses `bottom-(--bottom-bar)`, so the phone's bottom bar never covers it.
- [ ] Rows inside a `Card padding="none"` use `px-4 sm:px-5`, in line with the card's title.
- [ ] It works at 1280px (e2e viewport), 390px and in dark mode; the page's e2e spec passes (axe).

## Shell facts

`components/Shell.tsx`. The menu (14.75rem, on the ground) starts with the shop, which is a switcher
(`Menu`) when the user has several; settings and hide/show sidebar (`admin.sidebar`) are at the bottom. The
menu, the trail above the title and the `/settings` overview read one registry, `lib/nav.ts`; adding a nav
destination = one page there. Only the section of the current page is expanded. Settings pages have their own
menu in place of the shop's: the page's registry entry decides which one shows, not its URL.

Yellow counts come from `GET /admin/v1/todo` through `useTodo` (one cache with Home) and `waitingCounts`
(`lib/todo.ts`): a page counts its own waiting work, a section everything inside it. While the answer is
missing or failed there is no count. A new kind of waiting work is one row in `todoRows`; add the paths that
change it to `waitingWork` (`lib/queries.ts`), which counts again after every successful write to them. Writes
to orders, returns and bank transfers also move stock, so the same hook refreshes the product and stock lists.

"Running low" has one definition on the server, `StockFilter` (`crates/commerce/src/inventory.rs`): stock is
tracked and 5 or fewer are available, sold out included. The filters of Products and Inventory, both exports,
the stock column (`ProductStock`) and the count use it. The count leaves out drafts, archived products and
what may be sold when empty, because nobody has to act on them. The view "Running low" of Products is that
list with that count; "Out of stock" is the part of it with nothing left. The filter panel can change what a
view sets, so all tabs of Products share one `content` element: a new one would close the open panel.

The top bar has the search (`components/AdminSearch.tsx`, Ctrl+K or Cmd+K: pages from the registry, and
orders, products and customers through their `q`), a link to the shop, the assistant button, language and
account menus. On a phone a bottom bar has Home, Orders, Products, Design and More, which opens the whole
menu in a `Drawer`. The assistant (`components/assistant/Panel.tsx`) docks beside the content from `xl`, so
content is narrower than the window: page columns use container variants (`@4xl:`), not `xl:`. Content
renders in `main#main`, at most 82.5rem wide, and the container. e2e specs reach a page with `openPage` in
`e2e/admin/support.ts`, which opens its section first.

A shop without a real order starts Home with its first steps. The server decides them
(`crates/commerce/src/first_steps.rs`, inside `GET /admin/v1/todo`): each step has a `need` (checkout, law or
recommended) and its first `gap`, computed from the rules the checkout and the legal check use, never from a stored
tick. `lib/first-steps.ts` holds who may do a step and where each gap is closed; `firstSteps.why` and `firstSteps.do`
hold its sentence and its button. Below them owners and admins find the way to `/start`, where AI proposes the look, the
home page and the first products (`pages/ShopStart.tsx`), until the shop can sell; it is left out without AI and for a
merchant who brings a shop from elsewhere. Who answered at sign-up that they have a shop already gets the gap
`bring_products` until the first product exists; `MOVE_PAGE` (`lib/signup.ts`) says where it leads. Home has one `confirm`
button in every state with something to do. A new gap is one variant, one place and two texts. The steps are yellow while a
required one waits for this person; the recommended ones never are.

The guide is about the first order, so one public market is enough: it follows the one with the least left to do and says
nothing about the others. "Your shop can sell" means that the checkout would let a customer there order one piece of the
lightest product on sale. The first real order ends the guide: cash on delivery, a bank transfer, or an online payment
the provider reported in live mode (`provider_events.livemode`), never the mode the provider is in today.

Home (`pages/Home.tsx`) greets with what waits. Its `h1` stays "Home" for screen readers, because the
greeting changes while the page loads. Money is never added up across currencies.

## Screenshots

`docs/screenshots/pult/`: Home (light, dark, phone) and Orders. Only seeded demo data with fake identities
(`*.example`, `example.test` addresses); never shoot orders or customers of real people.
