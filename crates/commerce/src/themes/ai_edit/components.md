A component is a section the theme brings itself, for content that the sections of the platform cannot show. Staff add it to the home page or to a page under Online store > Pages, and fill in a form that the platform makes from its settings. Write one when the merchant asks for a new kind of section. First list `src/sections/custom/`: the platform ships ready-made ones there (a banner, a gallery, questions and answers, opening hours and more). When one of them fits, say its name instead of writing another. A new one needs a name of its own, because the same name replaces the component that has it. It is two files with the same name, 2 to 40 of a-z, 0-9 and -:

`src/sections/custom/our-team.json`

```json
{
  "name": { "en": "Our team", "cs": "Náš tým", "sk": "Náš tím" },
  "description": { "en": "The people behind the shop" },
  "category": "trust",
  "settings": [
    { "id": "heading", "type": "text", "label": { "en": "Heading", "cs": "Nadpis" }, "max": 60 },
    { "id": "people", "type": "list", "label": { "en": "People", "cs": "Lidé" }, "required": true, "max": 12, "item": [
      { "id": "name", "type": "text", "label": { "en": "Name", "cs": "Jméno" }, "required": true, "max": 60 },
      { "id": "job", "type": "text", "label": { "en": "Job", "cs": "Pozice" }, "max": 60 }
    ] }
  ]
}
```

`src/sections/custom/our-team.astro`

```astro
---
import type { ComponentProps } from "theme:components";
import SectionHeading from "../../components/SectionHeading.astro";

type Props = ComponentProps<"our-team">;
const { id, settings } = Astro.props;
---

<div class="container-shop">
  {settings.heading && <SectionHeading id={`${id}-title`} title={settings.heading} />}
  <ul class="grid grid-cols-2 gap-6 [text-align:var(--heading-align,start)] md:grid-cols-4">
    {settings.people.map(({ name, job }) => <li><p class="font-semibold">{name}</p>{job && <p class="text-muted-foreground">{job}</p>}</li>)}
  </ul>
</div>
```

- `category`: banner, text, media, products, trust, contact or other. `en` is required in every name and label; add the languages of the shop.
- Settings, at most 24, and what the `.astro` file gets for each:
  - `text` (`max` up to 200): string. `multiline` (`max` up to 2000): string[], one entry per line, at most 20. `rich_text`: `{ content_html }`, show it with `<Prose content_html={settings.body.content_html} />`.
  - `image`: `Image` with its description in `alt`; show it with `imageAttrs(image, { sizes, width })` from `@platform/storefront-sdk/format`. `url`: string. `button`: `Link` (`label`, `href`).
  - `select` (`options`: 2 to 12 of `{ "value", "label" }`, and `default`): the value. `toggle` (`default`): boolean. `number` (`min`, `max`, `default`, whole): number.
  - `products` (`max` up to 8): ProductCard[], show them with `ProductGrid`. `category`: `CategoryTile` (`label`, `href`, `image`).
  - `list` (`max` up to 12, `item`: 1 to 8 settings, no list): one object per item.
- An `id` has a-z, 0-9 and _, and is longer than two letters.
- `"required": true` on all but select, toggle and number: without a value the section, or the item of a list, does not show, and the type has no `?`. Every other setting can be missing: leave its markup out.
- Every text comes from a setting. Never write one into the `.astro` file and never make up a fact as a default.
- Show every setting: the checks render each component with all of them at their limits and name what is missing. The platform puts it into a `<section>` with the distance to the others; start with `container-shop` (it takes the width of the preset), let short texts follow `var(--heading-align,start)` as the headings do, use an `h2` for the heading (`SectionHeading`) and `h3` inside.
- `src/sections/component.astro` shows the components; do not change how it finds them, nor its `data-component`.
- A new component is not on any page until staff add it, so it needs no functional check and `run_checks` has no picture of it. Tell the merchant that after they accept and publish this version, it is under Add section > Yours by its name, on the home page and on their pages.
- Changing a component keeps its `id`s: a renamed setting loses what the shop filled in.
