---
title: Rules and checks
description: What a theme must not do, how fast it has to be, and why a version did not pass.
---

A version can be published only after it passed the checks. They exist so that a shop stays fast, readable and safe after a change.

## What code must not do

**Check** in the editor finds these without a build:

{{rules}}

`set:html` is allowed only for `description_html` and `content_html`, which the platform cleaned, and for `jsonLd()`.

These files have to stay. You can change what is in them:

- {{requiredRoutes}}
- {{requiredSections}}
- `src/sections/component.astro`, when the theme has components

When there is nothing of this kind, **Check** also looks at the types.

## How fast it has to be

The platform opens the home page, a category and a product in a real browser that behaves like a phone on a slow network. Each page has to stay within these limits:

{{budget}}

A shop without a category or a product to open is measured on the pages it has. When only colours, fonts or corners change, a shorter check is enough.

## What else is tried

- A visitor opens a category and a product, puts the product into the cart and goes on to the checkout. A shop with nothing to sell skips this.
- Every [component](/themes/components/) is shown with its settings filled in up to their limits.
- Your own tests in `checks/` run too.

## When a version did not pass

Click **Show why** at the version, or choose **Show the checks** in **Version history**. You see the page and the number.

| It says | Usually helps |
|---|---|
| `LCP ... ms` | A smaller picture at the top. Give it the right `sizes`, and `loading="lazy"` to all the others |
| `CLS ...` | A width and a height for every picture |
| `JS ... kB gz` | HTML and CSS instead of an island: `<details>`, `popover`, `<dialog>` |
| `axe: ...` | A label, a better contrast, or the right order of headings. The name is a rule of [axe](https://dequeuniversity.com/rules/axe/) |
| `third-party origins` | Put the file into `public/` |
| `... storefront calls per render` | Do not ask for data in a loop |

At most {{themes.builds}} versions of a shop are built and checked at a time. While they are, a new one is refused with `409 builds_in_progress`. A push from GitHub waits instead.
