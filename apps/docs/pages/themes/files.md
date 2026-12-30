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
| `src/sections/` | one file for each kind of section of the home page |
| `src/sections/custom/` | [components](/themes/components/) |
| `src/variants/` | the layouts that the ready-made themes choose from |
| `src/styles/global.css` | Tailwind and the shared classes: `container-shop`, `btn`, `chip` and others |
| `theme.tokens.json` | colours, fonts and corners |
| `public/` | files that are sent as they are |
| `checks/` | your own browser tests, `<name>.spec.ts` |

`package.json`, `astro.config.mjs`, `tsconfig.json` and the two files in `src/theme/` belong to the platform. You can read them, not change them. A theme cannot have packages of its own.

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

- Show an address from the data as it is. Build your own with `href("/search")` from `src/lib/i18n.ts`.
- Show a struck-through price only when the data has `reference_price`. The law says which price that may be, and the platform works it out.
- Do not store anything on the visitor's device. The consent of the visitor is the platform's job.

## Send an archive

You can send a whole theme from your own script. The key needs the scope `themes:write`. Leave out a folder that your theme does not have.

```bash
tar -czf theme.tar.gz src public checks theme.tokens.json
curl "$API/admin/v1/themes/revisions/upload" \
  -H "Authorization: Bearer $KEY" \
  -H "Content-Type: application/gzip" \
  --data-binary @theme.tar.gz
```

The answer is the new version. Read it again until its `status` is `ready` or `failed`:

```bash
curl "$API/admin/v1/themes/revisions/REVISION_ID" \
  -H "Authorization: Bearer $KEY"
```

To start from what the shop has, [read the files of a version](/reference/themes/#read-the-files-of-a-version).

| What | At most |
|---|---|
| Theme, packed | {{themes.packed}} |
| Theme, unpacked | {{themes.unpacked}} |
| Files and folders in the archive | {{themes.files}} |

A key cannot publish a version. A person does that in the admin.
