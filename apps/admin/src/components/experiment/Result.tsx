import {
  Alert,
  Button,
  buttonClass,
  Card,
  ConfirmDialog,
  Icon,
  linkClass,
  Menu,
  type MenuItem,
  showToast,
} from "@platform/ui";
import { A } from "@solidjs/router";
import { createMutation, type QueryClient, useQueryClient } from "@tanstack/solid-query";
import { createSignal, type JSX, Match, Show, Switch } from "solid-js";
import { contentLocales, formatDateTime, locale, say, t } from "../../i18n/index.ts";
import { formatNumber, formatPercent } from "../../lib/analytics.ts";
import { ApiError, api, type Schemas, tenantHeader, unwrap } from "../../lib/api.ts";
import { changeMessage, promotable } from "../../lib/experiments.ts";
import { tenantKey, useMembership } from "../../lib/me.ts";
import { useThemeVersion } from "../../lib/queries.ts";
import { resultOf, runningTime, verdictOf } from "../../lib/verdict.ts";
import { headingOf, lostSections } from "../home/names.ts";
import { ErrorText } from "../Plan.tsx";
import { leftOut } from "../theme/PresetGallery.tsx";
import { VersionPair } from "./Versions.tsx";

type Experiment = Schemas["Experiment"];
type Detail = Schemas["ExperimentDetail"];
type Action = "start" | "stop" | "promote";

export const DONE = {
  start: "experiments.actions.started",
  stop: "experiments.actions.stopped",
  promote: "experiments.actions.promoted",
} as const;
const FIXES: Record<
  string,
  {
    href: string;
    label: "experiments.cookieLink" | "homePage.pageTitle" | "experiments.form.themesLink";
  }
> = {
  cookie_policy_outdated: { href: "/content/legal", label: "experiments.cookieLink" },
  home_changed: { href: "/home-page", label: "homePage.pageTitle" },
  home_draft_changed: { href: "/home-page", label: "homePage.pageTitle" },
  nothing_to_test: { href: "/home-page", label: "homePage.pageTitle" },
  invalid_home: { href: "/home-page", label: "homePage.pageTitle" },
  home_picture_undescribed: { href: "/home-page", label: "homePage.pageTitle" },
  ai_run_not_accepted: { href: "/themes", label: "experiments.form.themesLink" },
  preset_outdated: { href: "/themes", label: "experiments.form.themesLink" },
};

export function post(action: Action, id: string, header = tenantHeader()) {
  const init = { params: { header, path: { id } } };
  switch (action) {
    case "start":
      return unwrap(api.POST("/admin/v1/experiments/{id}/start", init));
    case "stop":
      return unwrap(api.POST("/admin/v1/experiments/{id}/stop", init));
    case "promote":
      return unwrap(api.POST("/admin/v1/experiments/{id}/promote", init));
  }
}

export function Refusal(props: { error: unknown }) {
  const fix = () => (props.error instanceof ApiError ? FIXES[props.error.code] : undefined);
  return (
    <Alert tone="error">
      <ErrorText error={props.error} />
      <Show when={fix()}>
        {(f) => (
          <>
            {" "}
            <A href={f().href} class={linkClass}>
              {t(f().label)}
            </A>
          </>
        )}
      </Show>
    </Alert>
  );
}

export function refreshTests(qc: QueryClient, id: string, action: Action) {
  const stale = ["experiments", "look", "home-live"];
  if (action === "promote")
    stale.push("home-versions", "look-versions", "theme-revisions", "insights");
  const keys = [tenantKey("experiment", id), ...stale.map((name) => tenantKey(name))];
  return Promise.all(keys.map((queryKey) => qc.invalidateQueries({ queryKey })));
}

function Share(props: { arm: Schemas["ArmReadout"] }) {
  const num = (n: number) => formatNumber(n, locale());
  return (
    <Show
      when={props.arm.subjects > 0}
      fallback={
        <p class="text-sm text-muted-foreground">
          {t("experiments.result.notYet", { visitors: num(props.arm.assigned) })}
        </p>
      }
    >
      <p class="text-2xl font-bold text-heading">
        {formatPercent(props.arm.conversion_rate ?? 0, locale())}
      </p>
      <p class="text-sm text-muted-foreground">
        {t("experiments.result.bought", {
          buyers: num(props.arm.converters),
          visitors: num(props.arm.subjects),
        })}
      </p>
    </Show>
  );
}

export function ResultPanel(props: { detail: Detail; title: JSX.Element }) {
  const { can } = useMembership();
  const qc = useQueryClient();
  const e = () => props.detail.experiment;
  const key = () => tenantKey("experiment", e().id);
  const verdict = () => verdictOf(props.detail, locale());
  const [confirm, setConfirm] = createSignal<"stop" | "promote">();
  const action = createMutation(() => ({
    mutationFn: (a: Action) => post(a, e().id),
    onSuccess: (_: unknown, a: Action) =>
      showToast({ title: t(DONE[a]), closeLabel: t("common.close") }),
    onSettled: async (_d: unknown, _e: unknown, a: Action) => {
      setConfirm(undefined);
      await refreshTests(qc, e().id, a);
    },
  }));
  const reread = createMutation(() => ({
    mutationFn: () =>
      Promise.all(
        [key(), tenantKey("home-live")].map((queryKey) =>
          qc.refetchQueries({ queryKey }, { throwOnError: true }),
        ),
      ),
  }));
  const askToPromote = () => {
    setConfirm("promote");
    if (e().change.kind === "home") reread.mutate();
  };
  const nextTheme = useThemeVersion(() => {
    const { change } = e();
    return confirm() === "promote" && change.kind === "theme" ? change.revision_id : undefined;
  });
  const canPromote = () => e().change.kind !== "component" && promotable(e());
  const promote = (e: Experiment) => {
    if (e.change.kind === "theme")
      return {
        label: t("experiments.actions.promoteTheme", { number: e.change.revision_number }),
        title: t("experiments.actions.promoteThemeTitle", { number: e.change.revision_number }),
        body: t("experiments.actions.promoteThemeBody", { number: e.change.revision_number }),
      };
    if (e.change.kind === "look")
      return {
        label: t("experiments.actions.promoteLook"),
        title: t("experiments.actions.promoteLookTitle"),
        body: t("experiments.actions.promoteLookBody"),
      };
    if (e.change.kind === "home")
      return {
        label: t("experiments.actions.promoteHome"),
        title: t("experiments.actions.promoteHomeTitle"),
        body: [
          props.detail.home_changed ? t("experiments.actions.promoteHomeChanged") : "",
          t("experiments.actions.promoteHomeBody"),
        ]
          .filter(Boolean)
          .join(" "),
      };
    return {
      label: t("experiments.actions.promoteHero"),
      title: t("experiments.actions.promoteHeroTitle"),
      body: t("experiments.actions.promoteHeroBody"),
    };
  };

  const promoteQuestion = () => {
    if (reread.isPending) return t("common.loading");
    if (reread.isError) return t("experiments.actions.promoteUnchecked");
    const running = e().status === "running";
    return [
      `${say(verdict().title)}.`,
      promote(e()).body,
      lostSections(nextTheme),
      leftOut(nextTheme),
      running &&
        t(`experiments.actions.${verdict().next === "wait" ? "endsUndecided" : "promoteStops"}`),
    ]
      .filter(Boolean)
      .join(" ");
  };

  const more = (): MenuItem[] => [
    ...(canPromote() && verdict().next !== "useB"
      ? [{ label: t("experiments.actions.useB"), onSelect: askToPromote }]
      : []),
    ...(e().status === "running" && verdict().next !== "keepA"
      ? [
          {
            label: t("experiments.actions.keepA"),
            danger: true,
            onSelect: () => setConfirm("stop"),
          },
        ]
      : []),
  ];
  const step = () => (
    <Switch>
      <Match when={verdict().next === "useB" && canPromote()}>
        <Button variant="confirm" disabled={action.isPending} onClick={askToPromote}>
          {t("experiments.actions.useB")}
        </Button>
      </Match>
      <Match when={verdict().next === "keepA"}>
        <Button variant="confirm" disabled={action.isPending} onClick={() => setConfirm("stop")}>
          {t("experiments.actions.keepA")}
        </Button>
      </Match>
      <Match when={verdict().next === "theme"}>
        <A href="/themes" class={buttonClass({ variant: "confirm" })}>
          {t("experiments.form.themesLink")}
        </A>
      </Match>
      <Match when={verdict().next === "again"}>
        <A href="/experiments/new" class={buttonClass()}>
          {t("experiments.actions.again")}
        </A>
      </Match>
    </Switch>
  );

  return (
    <Card
      labelledBy={`test-${e().id}`}
      title={props.title}
      actions={
        <>
          <Show when={runningTime(e(), locale())}>
            {(time) => (
              <span class="figures text-sm font-semibold text-muted-foreground">
                {t(e().stopped_at ? "experiments.result.ran" : "experiments.result.runs", {
                  time: time(),
                })}
              </span>
            )}
          </Show>
          <Show when={can("admin") && more().length > 0}>
            {" "}
            <Menu
              triggerLabel={t("common.moreActions")}
              triggerClass={buttonClass({ category: "tertiary", iconOnly: true })}
              trigger={<Icon name="ellipsis_v" />}
              items={more()}
            />
          </Show>
        </>
      }
    >
      <div class="flex flex-col gap-4">
        <Show when={action.error}>{(error) => <Refusal error={error()} />}</Show>
        <VersionPair
          change={e().change}
          finished={e().status === "stopped"}
          better={verdict().better}
        >
          {(side) => <Show when={props.detail.readout}>{(r) => <Share arm={r()[side]} />}</Show>}
        </VersionPair>
        <Alert tone={verdict().tone}>
          <div class="flex flex-wrap items-center justify-between gap-x-6 gap-y-3">
            <div class="min-w-0 flex-1 basis-80">
              <p aria-live="polite" class="text-base font-semibold text-heading">
                {say(verdict().title)}
              </p>
              <p>
                {say(verdict().body)}
                <Show when={verdict().key === "used" && props.detail.readout}>
                  {" "}
                  {t("experiments.result.showed", {
                    result: say(resultOf(props.detail, locale()).title),
                  })}
                </Show>
              </p>
            </div>
            <Show when={can("admin")}>{step()}</Show>
          </div>
        </Alert>
      </div>
      <ConfirmDialog
        open={confirm() === "stop"}
        onOpenChange={(o) => !o && setConfirm(undefined)}
        title={t("experiments.actions.stopTitle")}
        description={t("experiments.actions.stopBody")}
        confirmLabel={t("experiments.actions.stop")}
        cancelLabel={t("common.cancel")}
        danger
        pending={action.isPending}
        onConfirm={() => action.mutate("stop")}
      />
      <ConfirmDialog
        open={confirm() === "promote" && canPromote()}
        onOpenChange={(o) => !o && setConfirm(undefined)}
        title={promote(e()).title}
        description={promoteQuestion()}
        liveDescription={e().change.kind === "home"}
        confirmLabel={reread.isError ? t("common.retry") : promote(e()).label}
        cancelLabel={t("common.cancel")}
        pending={action.isPending || reread.isPending || nextTheme.isFetching}
        onConfirm={() => (reread.isError ? reread.mutate() : action.mutate("promote"))}
      />
    </Card>
  );
}

const GIVEN_NAMES = ["home", "look", "home-text"];

export function testName(e: Experiment): string {
  const { change } = e;
  if (change.kind === "theme") return say(changeMessage(e));
  if (change.kind === "hero") {
    const { title, cta, subtitle } = change.hero;
    const text = [title, cta, subtitle]
      .map((t) => headingOf(t ?? {}, contentLocales()))
      .find(Boolean);
    if (text) return t("experiments.named", { text });
  }
  const own = GIVEN_NAMES.includes(e.name) ? formatDateTime(e.created_at) : e.name;
  return `${say(changeMessage(e))}, ${own}`;
}
