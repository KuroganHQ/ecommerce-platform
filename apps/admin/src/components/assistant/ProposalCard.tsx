import { Alert, Button, Checkbox, Spinner } from "@platform/ui";
import { A } from "@solidjs/router";
import { createMutation, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createSignal, For, Match, Show, Switch } from "solid-js";
import { contentLocales, errorMessage, t } from "../../i18n/index.ts";
import {
  type Change,
  displayValue,
  dropCachedRecords,
  isHtml,
  useEntityLink,
  useProposal,
} from "../../lib/ai.ts";
import { ApiError, api, tenantHeader, unwrap } from "../../lib/api.ts";
import { announce, openForm } from "../../lib/assistant.ts";
import { menuName } from "../../lib/content-api.ts";
import { tenantKey } from "../../lib/me.ts";
import { tickedAtFirst, wordNotOnPage } from "../../lib/search-console.ts";
import { fieldLabel } from "../AiMarks.tsx";
import { sanitizeHtml } from "../RichText.tsx";
import { announceOutcome, ChangeCard, Failure, failureReason } from "./parts.tsx";

function Value(props: { field: string; value: unknown; muted?: boolean }) {
  const text = () => displayValue(props.field, props.value);
  return (
    <div
      class="min-h-control rounded-md border border-border bg-subtle px-3 py-1.5 text-sm break-words [&_li]:ml-4 [&_li]:list-disc [&_p]:mb-1"
      classList={{ "text-muted-foreground": props.muted }}
    >
      <Show
        when={text()}
        fallback={<span class="text-faint-foreground italic">{t("ai.empty")}</span>}
      >
        <Show when={isHtml(props.field)} fallback={text()}>
          <div innerHTML={sanitizeHtml(text())} />
        </Show>
      </Show>
    </div>
  );
}

const warningTexts = (warnings: string[]) => [
  ...new Set(
    warnings.map((warning) => {
      const word = wordNotOnPage(warning)?.word;
      return word ? t("searchConsole.notOnPage", { word }) : warning;
    }),
  ),
];

const key = (c: Change) => `${c.locale}:${c.field}`;

export function ProposalCard(props: { id: string; awaited: boolean; onAgain?: () => void }) {
  const qc = useQueryClient();
  const proposal = useProposal(() => props.id);
  const entity = useEntityLink(() => {
    const p = proposal.data;
    return p && { type: p.entity_type, id: p.entity_id };
  });
  const [chosen, setChosen] = createSignal<ReadonlySet<string>>(new Set<string>());
  const [error, setError] = createSignal<unknown>();
  const code = () => {
    const e = error();
    return e instanceof ApiError ? e.code : undefined;
  };
  const stale = () => code() === "proposal_stale";
  const status = () => (stale() ? "stale" : (proposal.data?.status ?? "pending"));
  const name = () => {
    const p = proposal.data;
    if (p?.entity_type === "menu") return menuName(p.entity_id);
    const names = entity.data?.names;
    return (
      names &&
      contentLocales()
        .map((l) => names[l])
        .find(Boolean)
    );
  };
  const form = () => {
    const p = proposal.data;
    return p && openForm(p.entity_type, p.entity_id);
  };

  createEffect(() => {
    if (proposal.data?.status === "ready")
      setChosen(new Set(tickedAtFirst(proposal.data).map(key)));
  });
  const failedBecause = (reason: string) => t("ai.failed", { reason });
  const failureCode = () => proposal.data?.error ?? "unknown";
  announceOutcome(
    () => proposal.data?.status,
    () => failedBecause(failureReason(failureCode())),
    props.awaited,
  );

  const path = () => ({ params: { header: tenantHeader(), path: { id: props.id } } });
  const store = (p: typeof proposal.data) => qc.setQueryData(tenantKey("ai-proposal", props.id), p);
  const failed = (e: unknown) => {
    setError(e);
    if (code() === "proposal_not_ready") void proposal.refetch();
  };
  const accept = createMutation(() => ({
    mutationFn: () =>
      unwrap(
        api.POST("/admin/v1/ai/proposals/{id}/accept", {
          ...path(),
          body: {
            fields: (proposal.data?.changes ?? [])
              .filter((c) => chosen().has(key(c)))
              .map((c) => ({ locale: c.locale, field: c.field })),
          },
        }),
      ),
    onMutate: () => setError(undefined),
    onSuccess: (p) => {
      store(p);
      announce(t("ai.accepted"));
      const open = openForm(p.entity_type, p.entity_id);
      dropCachedRecords(qc, p.entity_type, open ? "leave to form" : "refetch");
      open?.onSaved?.();
    },
    onError: failed,
  }));
  const discard = createMutation(() => ({
    mutationFn: () => unwrap(api.POST("/admin/v1/ai/proposals/{id}/discard", path())),
    onMutate: () => setError(undefined),
    onSuccess: store,
    onError: failed,
  }));
  const toggle = (c: Change, on: boolean) => {
    const next = new Set(chosen());
    if (on) next.add(key(c));
    else next.delete(key(c));
    setChosen(next);
  };

  return (
    <ChangeCard
      id={props.id}
      status={status()}
      title={
        <Show when={entity.data?.href} fallback={t("ai.proposal")}>
          {(href) => (
            <A href={href()} class="hover:text-accent-700 hover:underline">
              {name() ?? t("ai.proposal")}
            </A>
          )}
        </Show>
      }
    >
      <Switch>
        <Match when={proposal.isError}>
          <Alert
            tone="error"
            actions={<Button onClick={() => void proposal.refetch()}>{t("common.retry")}</Button>}
          >
            {errorMessage(proposal.error)}
          </Alert>
        </Match>
        <Match when={status() === "pending"}>
          <p class="flex items-center gap-2 text-sm text-muted-foreground">
            <Spinner size="sm" />
            {proposal.data && proposal.data.progress.total > 1
              ? t("ai.translatedOf", {
                  done: proposal.data.progress.done,
                  total: proposal.data.progress.total,
                })
              : t("ai.generating")}
          </p>
        </Match>
        <Match when={status() === "accepted"}>
          <p class="text-sm">{t("ai.saved")}</p>
        </Match>
        <Match when={status() === "discarded"}>
          <p class="text-sm">{t("ai.discarded")}</p>
        </Match>
        <Match when={status() === "failed"}>
          <Failure code={failureCode()} wrap={failedBecause} onAgain={props.onAgain} />
        </Match>
        <Match when={stale()}>
          <div class="flex flex-col gap-3">
            <Alert tone="warning" live>
              {t("ai.stale")}
            </Alert>
            <div class="flex flex-wrap gap-2">
              <Show when={props.onAgain}>
                {(again) => <Button onClick={() => again()()}>{t("ai.askAgain")}</Button>}
              </Show>
              <Button
                category="tertiary"
                loading={discard.isPending}
                onClick={() => discard.mutate()}
              >
                {t("ai.discard")}
              </Button>
            </div>
          </div>
        </Match>
        <Match when={proposal.data?.status === "ready" && proposal.data}>
          {(p) => (
            <div class="flex flex-col gap-3">
              <p class="text-sm text-muted-foreground">{t("ai.proposalHint")}</p>
              <Show when={p().warnings.length > 0}>
                <Alert tone="warning" title={t("ai.warnings")}>
                  <ul class="ml-4 list-disc">
                    <For each={warningTexts(p().warnings)}>{(text) => <li>{text}</li>}</For>
                  </ul>
                </Alert>
              </Show>
              <ul class="flex flex-col gap-4" aria-label={t("ai.proposal")}>
                <For each={p().changes}>
                  {(c) => (
                    <li class="flex flex-col gap-2">
                      <Checkbox
                        label={fieldLabel(c.field, c.locale)}
                        checked={chosen().has(key(c))}
                        onChange={(on) => toggle(c, on)}
                      />
                      <For each={["before", "after"] as const}>
                        {(side) => (
                          <div class="flex flex-col gap-0.5">
                            <span class="text-xs font-semibold text-muted-foreground">
                              {t(`ai.${side}`)}
                            </span>
                            <Value field={c.field} value={c[side]} muted={side === "before"} />
                          </div>
                        )}
                      </For>
                    </li>
                  )}
                </For>
              </ul>
              <Show when={form()}>
                <p class="text-sm text-muted-foreground">{t("ai.unsavedHint")}</p>
              </Show>
              <Show when={error()}>
                <Alert tone="error">{errorMessage(error())}</Alert>
              </Show>
              <div class="flex flex-wrap gap-2">
                <Button
                  variant="confirm"
                  loading={accept.isPending}
                  disabled={chosen().size === 0}
                  onClick={() => accept.mutate()}
                >
                  {t("ai.accept", { count: chosen().size })}
                </Button>
                <Button loading={discard.isPending} onClick={() => discard.mutate()}>
                  {t("ai.discard")}
                </Button>
              </div>
            </div>
          )}
        </Match>
      </Switch>
    </ChangeCard>
  );
}
