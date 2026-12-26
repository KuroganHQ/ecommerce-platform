import { Badge, Icon, linkClass, SegmentedControl } from "@platform/ui";
import { createEffect, createMemo, createSignal, on, Show, untrack } from "solid-js";
import { t } from "../../../i18n/index.ts";
import { lookOf } from "../../../lib/direct-change.ts";
import { atPath, type previewMark } from "../../../lib/themes.ts";
import type { Direct } from "../DirectChange.tsx";
import { fittingScreen, PreviewFrame, type Screen, ScreenSwitch, useWidth } from "../Preview.tsx";

const MARKS = { running: "info", failed: "error" } as const;

export interface Shown {
  url: string;
  mark?: ReturnType<typeof previewMark>;
  note?: string;
}

export function Stage(props: {
  changed: Shown | undefined;
  live: string | undefined;
  direct: Direct;
}) {
  const { width, measure } = useWidth();
  const [chosen, setChosen] = createSignal<Screen>();
  const screen = () => chosen() ?? fittingScreen(width());
  const [side, setSide] = createSignal<"after" | "before">("after");
  const [path, setPath] = createSignal<string>();
  const proposal = () => props.direct.proposed();
  const comparable = createMemo(() => Boolean(proposal() || props.changed));
  createEffect(on(comparable, () => setSide("after")));
  const today = () => side() === "before" || !comparable();
  const source = () => {
    if (proposal()) return props.direct.url();
    return today() ? props.live : props.changed?.url;
  };
  const url = createMemo(
    on(source, (now) => {
      const page = untrack(path);
      return now && page && !untrack(props.direct.hasTexts) ? atPath(now, page) : now;
    }),
  );
  const sides = () => [
    { value: "after", label: t("themes.chat.compare.after") },
    { value: "before", label: t("themes.chat.compare.before") },
  ];
  const mark = () => {
    const m = today() ? undefined : props.changed?.mark;
    return m === "passed" ? undefined : m;
  };
  const note = () => {
    if (today()) return t("themes.chat.today");
    const waiting = proposal();
    if (waiting && lookOf(waiting.change)["colors.buy"]) return t("themes.chat.buyHint");
    return (!waiting && props.changed?.note) || t("themes.previewHint");
  };
  return (
    <div ref={measure} class="flex min-h-0 flex-1 flex-col gap-3">
      <div class="flex flex-wrap items-center gap-x-4 gap-y-2">
        <Show when={comparable()}>
          <SegmentedControl
            label={t("themes.chat.compare.label")}
            hideLabel
            value={side()}
            options={sides()}
            onChange={(value) => {
              setSide(value === "before" ? "before" : "after");
              if (props.direct.hasTexts()) props.direct.show();
            }}
          />
        </Show>
        <Show when={width()}>
          <ScreenSwitch value={screen()} onChange={setChosen} />
        </Show>
        <Show when={!proposal() && mark()}>
          {(m) => <Badge tone={MARKS[m()]}>{t(`themes.ai.marks.${m()}`)}</Badge>}
        </Show>
        <Show when={url()}>
          {(address) => (
            <a
              class={`ml-auto inline-flex items-center gap-1 text-sm ${linkClass}`}
              href={address()}
              target="_blank"
              rel="noopener noreferrer"
            >
              <span class="@max-4xl:sr-only">{t("themes.openTab")}</span>
              <Icon name="external-link" />
            </a>
          )}
        </Show>
      </div>
      <PreviewFrame
        title={t(today() ? "themes.chat.compare.before" : "themes.chat.compare.after")}
        url={url()}
        screen={screen()}
        class="h-[calc(100dvh-20rem)] min-h-96 @4xl:h-auto @4xl:min-h-0 @4xl:flex-1"
        onPage={setPath}
        {...(proposal() || today() ? props.direct.preview(today()) : {})}
      />
      <p class="text-xs text-muted-foreground">{note()}</p>
    </div>
  );
}
