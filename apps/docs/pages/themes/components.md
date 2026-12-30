---
title: Make a component
description: Two files make a new kind of section with a form that the shop fills in.
---

A component is a section that you invent, for the home page and for content pages such as About us. You write two files. The platform makes a form in the admin from them, so the shop fills in the texts and pictures itself.

At the end of this page the shop has a section **Pickup times** on its home page.

## 1. Create the two files

In the admin go to **Online store → Theme code**, click **New → New component** and call it `Pickup times`. You get two files in `src/sections/custom/` to start from. Replace what is in them.

`pickup-times.json` says what the shop can fill in:

{{file components/pickup-times.json}}

`pickup-times.astro` draws it:

{{file components/pickup-times.astro}}

If **New component** cannot be clicked, the version is older than components: it has no file `src/sections/component.astro`, which shows them. The menu says what to do.

## 2. Check, save and publish

Click **Check**, then **Save as a version**. When the version is ready, publish it under **Online store → Theme**.

## 3. Add it to the home page

Go to **Online store → Home page** and click **Add section**. The dialog shows a card for every section, and your components are under **Yours** too. Choose **Pickup times**. In a Czech admin it is **Časy vyzvednutí**, the Czech `name` from your file. Write a heading, add a day and fill in both **Day** and **Hours**: the section shows only when one day has both. Then publish the home page.

A content page has the same editor, with sections, a draft and the same **Add section**. Open the page under **Online store → Pages**. To add components to the content pages of an older theme, change `src/pages/pages/[slug].astro` so that it draws `page.sections`, and add `src/sections/page_text.astro`, which shows the text of a page as a section. A route that draws `page.blocks` shows only the title and text of the page.

## The .json file

| Field | Holds |
|---|---|
| `name` | The name in the admin, `{ "en": "...", "cs": "..." }`, at most 60 characters each. `en` is required and stands in for a missing language |
| `description` | A short text for the person who chooses a section, by language like `name`, at most 200 characters. You can leave it out |
| `category` | {{categories}} |
| `settings` | What the shop fills in, in the order of the form |

The name of both files is the key of the component: 2 to 40 of `a-z`, `0-9` and `-`, starting with a letter. The two files belong together, and nothing else belongs into the folder.

## Settings

Every setting has an `id`, a `type` and a `label`. The `label` is a text by language like `name`, at most 60 characters. The `id` has 1 to 32 of `a-z`, `0-9` and `_` and starts with a letter. Exactly two characters are refused, `h1` too, because languages have such short names. So is an `id` that ends with `_html`.

{{settings}}

- `options` and `default` of a `select`, `min`, `max` and `default` of a `number` and `item` of a `list` have to be there. You can leave out the others.
- An option is `{ "value": "left", "label": { "en": "Left" } }`.
- `"required": true` means that the section does not show without a value. In a list, the item does not show.
- `select`, `toggle` and `number` always have a value. `multiline`, `products` and `list` are an empty list when nothing is filled in. Any other setting that is not required can be missing: leave its markup out, as the sample does with the heading.
- `Image`, `ProductCard` and `ComponentProps` are types. With `type Props = ComponentProps<"pickup-times">`, as in the sample, **Check** finds a setting that your `.json` file does not have.
- A category without a picture has `image: null`.
- Where a picture and a `url` stand together without a text, the picture is all that the link has. The form then asks for a description of the picture.

## Limits

| What | At most |
|---|---|
| Components in a theme | {{components.most}} |
| Settings of a component | {{components.settings}} |
| Settings of one item of a list | {{components.inItem}} |
| Size of the `.json` file | {{components.file}} |

A list cannot hold another list.

## Rules for the .astro file

- Take every text from a setting. A text in the `.astro` file has one language, and the shop cannot change it.
- Show every setting. The checks use long sample texts and full lists, the default choice of a `select` and a `toggle` that is on. They fail when the component shows nothing, or when an address or the mark of a sample text, of the name of a product or of the description of a picture is not inside it. The label of a `button` has to be in a link that can be seen. For a `url` it is enough that the address is somewhere, so look in the preview whether it is a link. Look there at the other choices and at the full text too.
- Start with `container-shop`. `src/sections/component.astro` puts your component into a `<section>` and keeps the distance to the sections around it. Do not change how it does that.
- Use `h2` for the heading of the section, or `SectionHeading`, and `h3` inside.
- Build the `id` of your own elements from `id`: the same component can be on the page twice.

## Change it later

You can add, move and remove settings. Keep the `id` of a setting. Under a new one the page does not show what the shop filled in.

The platform's default theme brings ready-made components in the same folder, such as a banner, a gallery, questions and answers, and opening hours: read them as further examples. When a shop has a theme of its own that lacks some of them, **Add section** offers **Get the new sections**, which adds the missing files to a new version. It changes none of the shop's own files, with one exception: what the shop saved under **Online store → Colours, fonts and corners** is written into `theme.tokens.json`.
