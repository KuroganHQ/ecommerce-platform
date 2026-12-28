import { t, tn } from "@platform/storefront-sdk/format";
import type { FoundPoints, PickupPoint } from "@platform/storefront-sdk/types";
import {
  createEffect,
  createMemo,
  createSignal,
  For,
  on,
  onCleanup,
  onMount,
  Show,
} from "solid-js";
import { call } from "../lib/client";
import { hoursText } from "../lib/points";
import { Button, TextField } from "../ui.tsx";

const TYPING_PAUSE_MS = 300;

export default function PointList(props: {
  m: Record<string, string>;
  locale: string;
  methodId: string;
  country: string;
  postcode: string;
  offersCash: boolean;
  streets: boolean;
  disabled: boolean;
  problem: string;
  onChoose: (point: PickupPoint) => Promise<boolean>;
}) {
  const m = props.m;
  const [query, setQuery] = createSignal(props.postcode);
  const [answer, setAnswer] = createSignal<{ question: string; found: FoundPoints | null }>();
  let typed = false;
  let latest = 0;
  let field: HTMLInputElement | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => {
    clearTimeout(timer);
    latest = -1;
  });

  const text = () => query().trim();
  const askable = () => text().length > 1;
  const question = () =>
    new URLSearchParams({
      method_id: props.methodId,
      country: props.country,
      q: text(),
    }).toString();
  const answered = () => answer()?.question === question();

  async function search() {
    clearTimeout(timer);
    const turn = ++latest;
    if (!askable()) return setAnswer(undefined);
    const asked = question();
    const { data } = await call<FoundPoints>("GET", `/_p/checkout/pickup-points?${asked}`);
    if (turn === latest) setAnswer({ question: asked, found: data });
  }
  async function choose(point: PickupPoint) {
    if (!(await props.onChoose(point))) field?.focus();
  }
  function searchSoon() {
    clearTimeout(timer);
    timer = setTimeout(() => void search(), TYPING_PAUSE_MS);
  }
  onMount(() => void search());
  createEffect(
    on([() => props.methodId, () => props.country], () => void search(), { defer: true }),
  );
  createEffect(
    on(
      () => props.postcode,
      (postcode) => {
        if (typed) return;
        setQuery(postcode);
        searchSoon();
      },
      { defer: true },
    ),
  );

  const points = () => (askable() && answer()?.found?.points) || [];
  const summary = createMemo(() => {
    if (!askable()) return "";
    if (!answered()) return t(m, "checkout.points_loading");
    const found = answer()?.found;
    if (!found) return "";
    const { total, nearby } = found;
    if (total === 0) return t(m, "checkout.points_none");
    if (nearby) return t(m, "checkout.points_nearby", { postcode: text() });
    const shown = points().length;
    return shown < total
      ? t(m, props.streets ? "checkout.points_more" : "checkout.points_more_code", {
          shown,
          count: total,
        })
      : tn(m, props.locale, "checkout.points_found", total);
  });

  return (
    <div class="grid gap-3">
      <search
        onKeyDown={(e) => {
          if (e.key !== "Enter") return;
          e.preventDefault();
          void search();
        }}
      >
        <TextField
          ref={(el) => {
            field = el;
          }}
          type="search"
          label={t(m, props.streets ? "checkout.points_search" : "checkout.points_search_code")}
          name="pickup-point-search"
          autocomplete="off"
          maxLength={60}
          value={query()}
          error={props.problem}
          onChange={(value) => {
            typed = true;
            setQuery(value);
            searchSoon();
          }}
        />
      </search>
      <p role="status" class="text-sm text-muted-foreground empty:hidden">
        {summary()}
      </p>
      <Show when={answered() && !answer()?.found}>
        <div role="alert" class="grid justify-items-start gap-2 text-sm">
          <p>{t(m, "checkout.points_failed")}</p>
          <Button
            onClick={() => {
              field?.focus();
              setAnswer(undefined);
              void search();
            }}
          >
            {t(m, "checkout.points_retry")}
          </Button>
        </div>
      </Show>
      <Show when={points().length > 0}>
        <ul class="grid max-h-96 gap-2 overflow-y-auto" data-testid="pickup-points">
          <For each={points()}>
            {({ kind, hours, needs_app, ...point }) => (
              <li>
                <button
                  type="button"
                  disabled={props.disabled || !answered()}
                  class="grid min-h-11 w-full gap-0.5 rounded-md border border-border bg-card p-3 text-left text-sm hover:border-identity disabled:cursor-not-allowed disabled:opacity-60"
                  onClick={() => void choose(point)}
                >
                  <span class="flex flex-wrap justify-between gap-x-2">
                    <span class="font-semibold">{point.name}</span>
                    <span class="text-muted-foreground">
                      {t(m, kind === "box" ? "checkout.points_box" : "checkout.points_shop")}
                    </span>
                  </span>
                  <span>
                    {point.street}, {point.zip} {point.city}
                  </span>
                  <span class="text-muted-foreground">
                    {hoursText(hours, props.locale, t(m, "checkout.points_nonstop"))}
                  </span>
                  <Show when={needs_app}>
                    <span class="text-muted-foreground">{t(m, "checkout.points_needs_app")}</span>
                  </Show>
                  <Show when={props.offersCash && !point.takes_cash}>
                    <span class="text-muted-foreground">{t(m, "checkout.points_no_cash")}</span>
                  </Show>
                </button>
              </li>
            )}
          </For>
        </ul>
      </Show>
    </div>
  );
}
