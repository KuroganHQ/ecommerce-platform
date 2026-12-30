---
title: Make a component
description: Two files make a new kind of section with a form that the shop fills in.
---

A component is a section of the home page that you invent. You write two files. The platform makes a form in the admin from them, so the shop fills in the texts and pictures itself.

At the end of this page the shop has a section **Opening hours** on its home page.

## 1. Create the two files

In the admin go to **Online store → Theme code**, click **New → New component** and call it `Opening hours`. You get two files in `src/sections/custom/` to start from. Replace what is in them.

`opening-hours.json` says what the shop can fill in:

{{file components/opening-hours.json}}

`opening-hours.astro` draws it:

{{file components/opening-hours.astro}}

If **New component** cannot be clicked, the version is older than components: it has no file `src/sections/component.astro`, which shows them. The menu says what to do.

## 2. Check, save and publish

Click **Check**, then **Save as a version**. When the version is ready, publish it under **Online store → Theme**.

## 3. Add it to the home page

Go to **Online store → Home page** and click **Add section**. Choose **Opening hours**, write a heading, add a day and publish the home page.

## The .json file

| Field | Holds |
|---|---|
| `name` | The name in the admin, a text for each language, at most 60 characters. `en` is required and stands in for a missing one |
| `description` | A short text for the person who chooses a section, at most 200 characters. You can leave it out |
| `category` | {{categories}} |
| `settings` | What the shop fills in, in the order of the form |

The name of both files is the key of the component: 2 to 40 of `a-z`, `0-9` and `-`, starting with a letter. The two files belong together, and nothing else belongs into the folder.

## Settings

Every setting has an `id`, a `type` and a `label`. The `id` has 1 to 32 of `a-z`, `0-9` and `_` and starts with a letter. Two letters alone are refused, because they are the short name of a language. So is an `id` that ends with `_html`.

{{settings}}

- `"required": true` means that the section does not show without a value. In a list, the item does not show.
- `select`, `toggle` and `number` always have a value. `multiline`, `products` and `list` are an empty list when nothing is filled in. Any other setting that is not required can be missing: leave its markup out, as the sample does with the heading.
- The types come from your `.json` file. A wrong name in the `.astro` file is a problem in **Check**.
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
- Show every setting. The checks fill in everything up to its limit. They fail when the component shows nothing, leaves out a text, a product, a link or the description of a picture, or when a button is not a link.
- Start with `container-shop`. `src/sections/component.astro` puts your component into a `<section>` and keeps the distance to the sections around it. Do not change how it does that.
- Use `h2` for the heading of the section, or `SectionHeading`, and `h3` inside.
- Build the `id` of your own elements from `id`: the same component can be on the page twice.

## Change it later

You can add, move and remove settings. Keep the `id` of a setting. Under a new one the page does not show what the shop filled in.

Every theme that starts from the platform's default has two more examples: `columns` and `logo-strip`.
