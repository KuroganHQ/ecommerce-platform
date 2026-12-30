import { Alert } from "@platform/ui";
import { createQuery } from "@tanstack/solid-query";
import { createMemo, For, Show } from "solid-js";
import { contentLocales, t } from "../../i18n/index.ts";
import { api, tenantHeader, unwrap } from "../../lib/api.ts";
import { type Difference, type HomeContent, homeDifferences } from "../../lib/home-diff.ts";
import { sectionForm } from "../../lib/home-page.ts";
import { tenantKey } from "../../lib/me.ts";
import { Th, tableClass, tdClass } from "../Page.tsx";
import { headingOf, nameOf, typeName } from "./names.ts";

type Section = HomeContent["sections"][number];

const heroName = (hero: HomeContent["hero"]) =>
  [typeName("hero"), headingOf(hero.title ?? {}, contentLocales())].filter(Boolean).join(": ");

export function HomeChange(props: { tested: HomeContent; promoted: boolean }) {
  const live = createQuery(() => ({
    queryKey: tenantKey("home-live"),
    enabled: !props.promoted,
    queryFn: () => unwrap(api.GET("/admin/v1/home", { params: { header: tenantHeader() } })),
  }));
  const nameOfSection = (s: Section) =>
    nameOf(sectionForm(s), contentLocales(), live.data?.components);
  const rows = createMemo(() => {
    if (props.promoted || !live.data) return undefined;
    const { hero, sections } = homeDifferences(props.tested, live.data);
    const both = [...props.tested.sections, ...live.data.sections].filter((s) => !s.hidden);
    const label = (s: Section, at: number) => {
      const name = nameOfSection(s);
      const shared = both.some((x) => x.id !== s.id && nameOfSection(x) === name);
      return shared ? t("experiments.home.at", { name, position: at }) : name;
    };
    const first = { name: heroName(props.tested.hero), how: ["changed"] as Difference[] };
    return [
      ...(hero ? [first] : []),
      ...sections.map(({ section, how, at }) => ({ name: label(section, at), how })),
    ];
  });
  const all = () =>
    [
      heroName(props.tested.hero),
      ...props.tested.sections.filter((s) => !s.hidden).map(nameOfSection),
    ].join(" · ");
  return (
    <Show when={rows()} fallback={<p class="text-sm text-foreground wrap-anywhere">{all()}</p>}>
      {(found) => (
        <Show
          when={found().length > 0}
          fallback={<Alert tone="warning">{t("experiments.home.same")}</Alert>}
        >
          <section class="overflow-x-auto rounded-md border border-border">
            <table class={tableClass} aria-label={t("experiments.change.home")}>
              <thead>
                <tr>
                  <Th>{t("experiments.home.section")}</Th>
                  <Th>{t("experiments.home.how")}</Th>
                </tr>
              </thead>
              <tbody>
                <For each={found()}>
                  {({ name, how }) => (
                    <tr>
                      <th scope="row" class={`${tdClass} text-left font-normal wrap-anywhere`}>
                        {name}
                      </th>
                      <td class={`${tdClass} font-semibold text-heading`}>
                        {how.map((d) => t(`experiments.home.${d}`)).join(", ")}
                      </td>
                    </tr>
                  )}
                </For>
              </tbody>
            </table>
          </section>
        </Show>
      )}
    </Show>
  );
}
