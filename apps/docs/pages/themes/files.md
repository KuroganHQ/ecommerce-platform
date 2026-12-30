---
title: What is in a theme
description: The files of a theme, where its data comes from, and how to send a theme as an archive.
---

| Path | Holds |
|---|---|
| `src/pages/` | one file for each kind of page: home, category, product, search, content page, blog, 404 |
| `src/layouts/Base.astro` | what is around every page: head, header, footer, consent banner |
| `src/components/` | parts drawn on the server, without JavaScript |
| `src/islands/` | the parts that need JavaScript, in Solid: search, cart, variants of a product and others |
| `src/sections/` | one file for each kind of section of the home page and of content pages. `page_text.astro` shows the text of a content page |
| `src/sections/custom/` | [components](/themes/components/) |
| `src/variants/` | the layouts that the ready-made themes choose from |
| `src/styles/global.css` | Tailwind and the shared classes: `container-shop`, `btn`, `chip` and others |
| `theme.tokens.json` | colours, fonts and corners |
| `public/` | files that are sent as they are |
| `checks/` | [your own browser tests](/themes/checks/#what-else-is-tried) |

## Files of the platform

- `package.json`, `astro.config.mjs` and `tsconfig.json`: the platform always builds with its own. You can leave them out of a repository or an archive. If they are there, they have to be the same as the platform's. Only the `name` in `package.json` can differ. So a theme cannot have packages of its own.
- `src/theme/presets.json` and `src/theme/active.json`: the ready-made themes and the chosen one. You cannot change them in the code editor, nor when you save single files over the API. From GitHub or in an archive they can change, and the checks look whether they are right.

## Colours, fonts and corners

Change them in `theme.tokens.json`, not in the classes. A colour called `buy` gives you the classes `bg-buy` and `text-buy`. A colour that you add also needs a line in the block `@theme reference` of `src/styles/global.css`. The checkout uses the same file.

The shop can also change them in the admin, without code. A colour written straight into a class does not follow that.

## Data

A page asks the platform for the shop and for its own data. This is the home page:

```astro
---
import { storefront } from "../lib/storefront";

const sf = storefront(Astro.request);
const [shop, home] = await Promise.all([sf.shop(), sf.home()]);
---
```

The others are `category`, `product`, `search`, `suggest`, `cms`, `blog`, `blogPost` and `recommendations`. The answer is already in the right language, market and currency. A theme has no other source of data and no access to other sites.

- Show an address from the data as it is. For your own, import `i18n` from `src/lib/i18n.ts` and write `const { href } = i18n(shop)`. Then `href("/search")` is right in every language.
- Show a struck-through price only when the data has `reference_price`. The law says which price that may be, and the platform works it out.
- To keep something on the visitor's device, use `consentStorage("personalization")` from `@platform/storefront-sdk/client`. It keeps nothing until the visitor agrees, and deletes it when they change their mind. See `src/islands/RecentlyViewedList.tsx`.

## Send an archive

You can send a whole theme from your own script. The key needs the scope `themes:write`. Leave out a folder that your theme does not have.

```bash
tar -czf theme.tar.gz src public checks theme.tokens.json
curl "$API/admin/v1/themes/revisions/upload" \
  -H "Authorization: Bearer $KEY" \
  -H "Content-Type: application/gzip" \
  --data-binary @theme.tar.gz
```

Take the `id` from the answer. Then ask for the version until `revision.status` is `ready` or `failed`:

```bash
curl -s "$API/admin/v1/themes/revisions/REVISION_ID" \
  -H "Authorization: Bearer $KEY" | jq -r .revision.status
```

To start from what the shop has, [read the files of a version](/reference/themes/#read-the-files-of-a-version).

| What | At most |
|---|---|
| Theme, packed | {{themes.packed}} |
| Theme, unpacked | {{themes.unpacked}} |
| Files and folders in the archive | {{themes.files}} |

A key cannot publish a version. A person does that in the admin.
