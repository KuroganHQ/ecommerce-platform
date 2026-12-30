---
title: Rules and checks
description: What a theme must not do, how fast it has to be, and why a version did not pass.
---

A version can be published only after it passed the checks. They exist so that a shop stays fast, readable and safe after a change.

## What code must not do

**Check** in the editor finds these without a build:

{{rules}}

When it finds none of them, **Check** also looks at the types.

### Files that have to stay

You can change what is in them:

- every theme: {{requiredRoutes}}
- a theme with files in `src/sections/`: {{requiredSections}}
- a theme with components: `src/sections/component.astro`

## How fast it has to be

The platform opens these pages in a real browser that behaves like a phone on a slow network:

- a home page with samples: every kind of section that a home page can have, filled up to its limits. It is not the home page that the shop has now
- pages with your [components](/themes/components/), with long sample texts and full lists
- a category of the shop and a product in it, when the platform finds a suitable pair

Each page has to stay within these limits:

{{budget}}

The JavaScript is counted twice: once as it is, and once with the small script by which the platform measures the visits of those who agreed. Both have to fit.

Colours, fonts and corners that the shop changes in the admin without code make no version. The platform only checks the values and the contrast. The same change in `theme.tokens.json` makes a version, which goes through everything on this page.

## What else is tried

- A visitor opens a category and a product, puts the product into the cart and clicks through to the checkout. A preview has no real checkout, only a page that says so, and there the test ends. This is skipped when no active product has a current price. When it runs, it needs a category that it can open and a product that it can put into the cart.
- Every component has to show [its sample texts](/themes/components/#rules-for-the-astro-file).
- Your own tests run when at least one of them is directly in `checks/` and has only letters, digits, `_` or `-` in its name before `.spec.ts`, for example `footer-mobile.spec.ts`. Playwright can then also run `.spec.ts` files with more dots in the name or in folders inside `checks/`.

## When a version did not pass

Click **Show why** at the version. In **Version history** it is among the actions of the version. The report says what is wrong and on which page. **Show measured values** has the numbers of every page, when the version got as far as the measuring.

| It says | Usually helps |
|---|---|
| `LCP ... ms` | A smaller picture at the top. Give it the right `sizes`, and `loading="lazy"` to all the others |
| `CLS ...` | A width and a height for every picture |
| `JS ... kB gz` | HTML and CSS instead of an island: `<details>`, `popover`, `<dialog>` |
| `axe: ...` | A label, a better contrast, or the right order of headings. The name is a rule of [axe](https://dequeuniversity.com/rules/axe/) |
| `third-party origins` | Put the file into `public/` |
| `... storefront calls per render` | Do not ask for data in a loop |
| `the component ... does not show ...` | Show that setting in the `.astro` file |

At most {{themes.builds}} versions of a shop are built and checked at a time. While they are, a new one is refused with `409 builds_in_progress`. A push from GitHub waits instead.
