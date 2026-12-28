import { linkClass, SelectField } from "@platform/ui";
import { A } from "@solidjs/router";
import { languageInText, locale, t } from "../i18n/index.ts";
import type { Schemas } from "../lib/api.ts";
import { firstContent, useContentPages } from "../lib/content-api.ts";
import { pageState } from "../lib/content-form.ts";
import { QueryState } from "./Page.tsx";

export function whereShown(page: Schemas["PageSummary"]): string {
  const list = new Intl.ListFormat(locale(), { type: "conjunction" });
  return t("sizeGuide.where", {
    languages: list.format(Object.keys(page.title).map(languageInText)),
  });
}

export function SizeGuideSelect(props: {
  value: string;
  onChange: (id: string) => void;
  none: string;
  noneHint: string;
}) {
  const pages = useContentPages();
  return (
    <QueryState query={pages}>
      {(all) => {
        const chosen = () => all.items.find((p) => p.id === props.value);
        const hint = () => {
          const page = chosen();
          if (!page) return props.noneHint;
          return pageState(page) === "published"
            ? `${t("sizeGuide.shown")} ${whereShown(page)}`
            : t("sizeGuide.hidden");
        };
        return (
          <div class="flex flex-col gap-2">
            <SelectField
              label={t("sizeGuide.label")}
              value={props.value}
              options={[
                { value: "", label: props.none },
                ...all.items
                  .filter((p) => p.kind === "page" || p.id === props.value)
                  .map((p) => ({ value: p.id, label: firstContent(p.title) })),
              ]}
              description={hint()}
              onChange={props.onChange}
            />
            <A
              href={`/content/pages/${chosen()?.id ?? "new"}`}
              target="_blank"
              class={`self-start text-sm ${linkClass}`}
            >
              {t(chosen() ? "sizeGuide.open" : "sizeGuide.write")}
            </A>
          </div>
        );
      }}
    </QueryState>
  );
}
