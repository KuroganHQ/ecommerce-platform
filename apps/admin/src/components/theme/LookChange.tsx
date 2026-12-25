import { Alert } from "@platform/ui";
import { For, Show } from "solid-js";
import { t } from "../../i18n/index.ts";
import { fontName, type TokenGroups, tokenGroups } from "../../lib/themes.ts";
import { Th, tableClass, tdClass } from "../Page.tsx";
import { Swatches, valueName } from "./LookFields.tsx";

const valuesOf = (tokens: TokenGroups) =>
  Object.fromEntries(
    (["colors", "fonts", "radius"] as const).flatMap((group) =>
      Object.entries(tokens[group]).map(([key, value]) => [`${group}.${key}`, value]),
    ),
  );

function Value(props: { of: string; value: string }) {
  return (
    <span class="flex flex-wrap items-center gap-x-2">
      <Show when={props.of.startsWith("colors.")}>
        <Swatches colors={[props.value]} />
      </Show>
      {props.of.startsWith("fonts.") ? fontName(props.value) : props.value}
    </span>
  );
}

export function LookChange(props: { tokens: unknown; live: unknown }) {
  const changed = () => Object.entries(valuesOf(tokenGroups(props.tokens)));
  const live = () => (props.live ? valuesOf(tokenGroups(props.live)) : undefined);
  const same = () => {
    const now = live();
    return now && changed().every(([key, value]) => (now[key] ?? value) === value);
  };
  return (
    <>
      <Show when={same()}>
        <Alert tone="warning">{t("experiments.look.same")}</Alert>
      </Show>
      <section class="overflow-x-auto rounded-md border border-border">
        <table class={tableClass} aria-label={t("experiments.change.look")}>
          <thead>
            <tr>
              <Th>{t("experiments.look.value")}</Th>
              <Show when={live()}>
                <Th>{t("experiments.textNow")}</Th>
              </Show>
              <Th>{t("experiments.look.new")}</Th>
            </tr>
          </thead>
          <tbody>
            <For each={changed()}>
              {([key, value]) => (
                <tr>
                  <th
                    scope="row"
                    class={`${tdClass} text-left font-normal text-muted-foreground wrap-anywhere`}
                  >
                    {valueName(key)}
                  </th>
                  <Show when={live()}>
                    {(now) => (
                      <td class={tdClass}>
                        <Show when={now()[key]} fallback={t("experiments.look.gone")}>
                          {(v) => <Value of={key} value={v()} />}
                        </Show>
                      </td>
                    )}
                  </Show>
                  <td class={`${tdClass} font-semibold text-heading`}>
                    <Value of={key} value={value} />
                  </td>
                </tr>
              )}
            </For>
          </tbody>
        </table>
      </section>
    </>
  );
}
