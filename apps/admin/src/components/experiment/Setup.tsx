import { Alert, Button, Card, linkClass } from "@platform/ui";
import { A } from "@solidjs/router";
import { createQuery } from "@tanstack/solid-query";
import { createUniqueId, For, type JSX, Show } from "solid-js";
import { t } from "../../i18n/index.ts";
import { api, tenantHeader, unwrap } from "../../lib/api.ts";
import { tenantKey } from "../../lib/me.ts";
import { type Planned, stillNeeded } from "../../lib/test-setup.ts";
import { EstimateNote, estimateQuery } from "../EstimateNote.tsx";
import { Refusal } from "./Result.tsx";

export const testsQuery = () => ({
  queryKey: tenantKey("experiments"),
  queryFn: () => unwrap(api.GET("/admin/v1/experiments", { params: { header: tenantHeader() } })),
});

export type Compared = "home" | "hero" | "theme" | "look" | "ai" | "component";

export const Fact = (props: { children: JSX.Element }) => (
  <strong class="font-semibold text-heading">{props.children}</strong>
);

export function Sentence(props: { kind: Compared; children: JSX.Element }) {
  const now = () => (props.kind === "home" || props.kind === "hero" ? "page" : "theme");
  return (
    <div class="text-lg leading-loose text-foreground">
      {t("experiments.setup.compare")} <Fact>{t(`experiments.setup.now.${now()}`)}</Fact>{" "}
      {t("experiments.setup.with")} {props.children}
      {t("experiments.setup.show")} <Fact>{t("experiments.setup.who")}</Fact>
      {t("experiments.setup.wins")} <Fact>{t("experiments.setup.what")}</Fact>
      {t("experiments.setup.end")}
    </div>
  );
}

export function BeforeStart(props: {
  plan: Planned;
  starting: boolean;
  preparing?: boolean;
  error: unknown;
  onStart: () => void;
  onPrepare?: () => void;
  onTexts?: () => void;
}) {
  const id = createUniqueId();
  const tests = createQuery(() => ({ ...testsQuery(), refetchOnMount: "always" as const }));
  const estimate = createQuery(() => ({ ...estimateQuery(), refetchOnMount: "always" as const }));
  const needs = () =>
    stillNeeded(props.plan, {
      tests: tests.data?.items,
      cookiePageReady: estimate.data?.cookie_page_ready,
    });
  const busy = () => props.starting || Boolean(props.preparing);
  return (
    <Card labelledBy={id} title={t("experiments.setup.before")}>
      <div class="flex flex-col gap-4">
        <Show when={needs().length > 0}>
          <Alert tone="turn" title={t("experiments.setup.needsTitle")} live>
            <ul class="flex flex-col gap-1.5">
              <For each={needs()}>
                {(need) => (
                  <li class="flex flex-wrap items-baseline gap-x-2">
                    <span>{t(`experiments.setup.needs.${need.key}`)}</span>
                    <Show
                      when={need.href}
                      fallback={
                        <button type="button" class={linkClass} onClick={() => props.onTexts?.()}>
                          {t(`experiments.setup.fix.${need.key}`)}
                        </button>
                      }
                    >
                      {(href) => (
                        <A href={href()} class={linkClass}>
                          {t(`experiments.setup.fix.${need.key}`)}
                        </A>
                      )}
                    </Show>
                  </li>
                )}
              </For>
            </ul>
          </Alert>
        </Show>
        <EstimateNote />
        <p class="text-sm text-muted-foreground">{t("experiments.setup.consent")}</p>
        <Show when={props.error}>{(error) => <Refusal error={error()} />}</Show>
        <div class="flex flex-wrap gap-2">
          <Button
            variant="confirm"
            loading={props.starting}
            disabled={busy() || needs().length > 0 || tests.isPending || estimate.isPending}
            onClick={() => props.onStart()}
          >
            {t("experiments.actions.start")}
          </Button>
          <Show when={props.onPrepare}>
            {(prepare) => (
              <Button
                loading={props.preparing}
                disabled={busy() || needs().some((need) => !need.later)}
                onClick={() => prepare()()}
              >
                {t("experiments.setup.later")}
              </Button>
            )}
          </Show>
        </div>
      </div>
    </Card>
  );
}
