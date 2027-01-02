import { Alert, linkClass } from "@platform/ui";
import { A, useLocation } from "@solidjs/router";
import { createMemo, type JSX, Show } from "solid-js";
import { errorMessage, formatDate, plural, t } from "../i18n/index.ts";
import { useMembership } from "../lib/me.ts";
import { type Feature, needsPlan, noticeOf, useShopPlan } from "../lib/plan.ts";

export function ToPlans() {
  const { can } = useMembership();
  return (
    <Show when={can("owner")} fallback={t("billing.askOwner")}>
      <A href="/billing" class={`whitespace-nowrap ${linkClass}`}>
        {t("billing.seePlans")}
      </A>
    </Show>
  );
}

export function PlanWay(props: { error: unknown }) {
  return (
    <Show when={needsPlan(props.error)}>
      <ToPlans />
    </Show>
  );
}

export function ErrorText(props: { error: unknown }) {
  return (
    <>
      {typeof props.error === "string" ? props.error : errorMessage(props.error)}{" "}
      <PlanWay error={props.error} />
    </>
  );
}

export function PlanLacks(props: { feature: Feature; class?: string }) {
  const plan = useShopPlan();
  return (
    <Show when={plan.data?.limits?.[props.feature] === false}>
      <Alert class={props.class}>
        {t(`billing.lacks.${props.feature}`)} <ToPlans />
      </Alert>
    </Show>
  );
}

export function TestsAllowed() {
  const plan = useShopPlan();
  return (
    <Show when={plan.data?.limits?.experiments}>
      {(count) => (
        <p class="mb-4 text-sm text-muted-foreground">
          {t("billing.testsAllowed", { count: count() })} <ToPlans />
        </p>
      )}
    </Show>
  );
}

const TONES = { trial: "info", grace: "turn", closed: "error" } as const;

export function PlanNotice() {
  const plan = useShopPlan();
  const location = useLocation();
  const notice = createMemo(() => plan.data && noticeOf(plan.data.shop));
  const said = (): JSX.Element => {
    const n = notice();
    if (!n) return undefined;
    if (n.kind === "trial")
      return n.days ? plural("billing.trialLeft", n.days) : t("billing.trialOver");
    return `${n.kind === "grace" ? t("billing.graceTitle", { date: formatDate(n.until) }) : t("billing.closedTitle")}.`;
  };
  return (
    <Show when={location.pathname !== "/billing" && notice()}>
      {(n) => (
        <Alert tone={TONES[n().kind]} class="mb-4">
          {said()} <ToPlans />
        </Alert>
      )}
    </Show>
  );
}
