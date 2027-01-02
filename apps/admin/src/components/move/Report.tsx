import { Alert, Button, Card, Collapse, Icon, type IconName, linkClass } from "@platform/ui";
import { A } from "@solidjs/router";
import { For, type JSX, Show } from "solid-js";
import { formatDay, locale, t } from "../../i18n/index.ts";
import { formatNumber } from "../../lib/analytics.ts";
import { formatMoney } from "../../lib/money.ts";
import { gain, type NoteGroup, noteRows, type PartReport } from "../../lib/moving.ts";
import { TurnBlock } from "../home/TurnBlock.tsx";
import { partError } from "./shared.ts";

const num = (n: number) => formatNumber(n, locale());

const ICONS: Record<PartReport["part"], IconName> = {
  categories: "list-task",
  products: "package",
  customers: "users",
  marketing: "mail",
  orders: "archive",
  pages: "document",
  menus: "hamburger",
  coupons: "tag",
  reviews: "star",
  redirects: "link",
};

/** Answers in order: what will I have, what do I have to do, what is missing, what changed. */
export function Report(props: { parts: PartReport[]; title: string; handFirst?: boolean }) {
  const have = () =>
    props.parts.filter((p) => gain(p).total > 0 || p.error || p.read > 0 || p.left_out > 0);
  return (
    <>
      <Card labelledBy="move-have" title={props.title} padding="none">
        <ul class="divide-y divide-border" aria-labelledby="move-have">
          <For each={have()}>{(p) => <Have part={p} />}</For>
        </ul>
      </Card>
      <Hand parts={props.parts} />
      <Notes parts={props.parts} group="stays" title={t("move.stays")} id="move-stays" />
      <Notes parts={props.parts} group="know" title={t("move.know")} id="move-know" />
    </>
  );
}

function Have(props: { part: PartReport }) {
  const g = () => gain(props.part);
  const made = () => {
    const { counts } = g();
    const only = counts[0];
    const said =
      counts.length === 1 && only?.key === "created"
        ? [t("move.allNew")]
        : counts.map((c) => t(`move.counts.${c.key}`, { n: num(c.n) }));
    if (props.part.left_out) said.push(t("move.counts.left_out", { n: num(props.part.left_out) }));
    if (props.part.active) said.push(t("move.counts.active", { n: num(props.part.active) }));
    if (props.part.pictures) said.push(t("move.pictures.count", { n: num(props.part.pictures) }));
    return said.join(" · ");
  };
  const money = () =>
    Object.entries(props.part.sums)
      .map(([currency, minor]) => formatMoney(minor, currency, locale()))
      .join(" + ");
  const span = () => {
    const { from, to } = props.part;
    return from && to
      ? t("move.between", { from: formatDay(from.slice(0, 10)), to: formatDay(to.slice(0, 10)) })
      : "";
  };
  return (
    <li class="flex gap-4 px-4 py-3.5 sm:px-5">
      <span class="grid size-10 shrink-0 place-items-center rounded-md bg-subtle text-muted-foreground">
        <Icon name={ICONS[props.part.part]} size={20} />
      </span>
      <div class="flex min-w-0 flex-1 flex-col gap-0.5 text-sm">
        <p class="flex flex-wrap items-baseline justify-between gap-x-4">
          <span class="text-base font-semibold text-heading">
            {t(`move.part.${props.part.part}`)}
          </span>
          <span class="figures text-xl font-bold text-heading">{num(g().total)}</span>
        </p>
        <p class="figures text-muted-foreground">{made()}</p>
        <Show when={money() || span()}>
          <p class="figures text-muted-foreground">
            {[money(), span()].filter(Boolean).join(" · ")}
          </p>
        </Show>
        <Show when={props.part.examples.length}>
          <p class="wrap-anywhere text-muted-foreground">
            {t("move.examples", { names: props.part.examples.slice(0, 3).join(", ") })}
          </p>
        </Show>
        <Show when={props.part.error}>
          {(error) => (
            <p class="text-error-700">{t("move.partError", { why: partError(error()) })}</p>
          )}
        </Show>
      </div>
    </li>
  );
}

function Hand(props: { parts: PartReport[] }) {
  const rows = () => noteRows(props.parts, "hand");
  return (
    <TurnBlock id="move-hand" title={t("move.hand")} waits={rows().length > 0}>
      <Show
        when={rows().length}
        fallback={
          <p class="flex items-center gap-2.5 px-4 pt-1 pb-4 text-sm sm:px-5">
            <Icon name="check-circle" class="shrink-0 text-success-600" />
            {t("move.handNone")}
          </p>
        }
      >
        <NoteList parts={props.parts} group="hand" />
      </Show>
    </TurnBlock>
  );
}

function Notes(props: { parts: PartReport[]; group: NoteGroup; title: string; id: string }) {
  return (
    <Show when={noteRows(props.parts, props.group).length}>
      <Card labelledBy={props.id} title={props.title} padding="none">
        <NoteList parts={props.parts} group={props.group} />
      </Card>
    </Show>
  );
}

function NoteList(props: { parts: PartReport[]; group: NoteGroup }): JSX.Element {
  return (
    <ul class="divide-y divide-border">
      <For each={noteRows(props.parts, props.group)}>
        {(n) => (
          <li class="flex gap-4 px-4 py-3 text-sm sm:px-5">
            <span class="figures min-w-10 shrink-0 text-right text-base font-bold text-heading">
              {num(n.count)}
            </span>
            <div class="flex min-w-0 flex-1 flex-col gap-1">
              <p class="text-pretty">
                <span class="sr-only">{t(`move.part.${n.part}`)}: </span>
                <Show when={n.href} fallback={t(n.text)}>
                  {(href) => (
                    <A href={href()} class={linkClass}>
                      {t(n.text)}
                    </A>
                  )}
                </Show>
              </p>
              <Show when={n.examples.length}>
                <p class="text-xs wrap-anywhere text-muted-foreground">
                  {t(`move.part.${n.part}`)}: {n.examples.join(", ")}
                </p>
              </Show>
            </div>
          </li>
        )}
      </For>
    </ul>
  );
}

export function Pictures(props: {
  pictures: {
    waiting: number;
    processing: number;
    done: number;
    failed: number;
    failed_examples: string[];
  };
  retrying: boolean;
  onRetry: () => void;
}) {
  const total = () => props.pictures.waiting + props.pictures.processing + ready();
  const ready = () => props.pictures.done;
  const left = () => props.pictures.waiting + props.pictures.processing;
  return (
    <Show when={total() + props.pictures.failed > 0}>
      <Card labelledBy="move-pictures" title={t("move.pictures.title")}>
        <div class="flex flex-col gap-3 text-sm">
          <Show when={total()}>
            <p role="status">
              {left()
                ? t("move.pictures.coming", { done: num(ready()), total: num(total()) })
                : t("move.pictures.done", { total: num(total()) })}
            </p>
          </Show>
          <Show when={props.pictures.failed}>
            <Alert
              tone="warning"
              actions={
                <Button size="small" loading={props.retrying} onClick={props.onRetry}>
                  {t("move.pictures.retry")}
                </Button>
              }
            >
              <p>{t("move.pictures.failed", { n: num(props.pictures.failed) })}</p>
              <Collapse summary={t("move.examples", { names: "" }).replace(/:\s*$/, "")}>
                <ul class="text-xs wrap-anywhere">
                  <For each={props.pictures.failed_examples}>{(url) => <li>{url}</li>}</For>
                </ul>
              </Collapse>
            </Alert>
          </Show>
        </div>
      </Card>
    </Show>
  );
}
