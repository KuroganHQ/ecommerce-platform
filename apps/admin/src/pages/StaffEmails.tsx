import { Alert, Button, Card, showToast, TextField, Toggle } from "@platform/ui";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createSignal, Index, Show } from "solid-js";
import { PageHeader, QueryState, Th, tableClass, tdClass } from "../components/Page.tsx";
import { errorMessage, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { claims } from "../lib/session.ts";

type Emails = Schemas["StaffEmails"];
type Change = Schemas["StaffEmailChange"];

function LimitForm(props: { limit: number | null; onSaved: () => Promise<void> }) {
  const [value, setValue] = createSignal(props.limit?.toString() ?? "");
  const [error, setError] = createSignal<string>();
  const save = createMutation(() => ({
    mutationFn: (limit: number | null) =>
      unwrap(
        api.PUT("/admin/v1/staff-emails/limit", {
          params: { header: tenantHeader() },
          body: { low_stock_limit: limit },
        }),
      ),
    onSuccess: async () => {
      await props.onSaved();
      showToast({ title: t("staffEmails.limitSaved"), closeLabel: t("common.close") });
    },
    onError: (err) => setError(errorMessage(err)),
  }));
  return (
    <form
      class="flex flex-col items-start gap-4"
      onSubmit={(e) => {
        e.preventDefault();
        const typed = value().trim();
        if (typed && !/^\d+$/.test(typed)) return setError(t("errors.invalid_quantity"));
        setError(undefined);
        save.mutate(typed ? Number(typed) : null);
      }}
    >
      <TextField
        class="w-full max-w-sm"
        inputClass="figures"
        label={t("staffEmails.limit")}
        description={t("staffEmails.limitHint")}
        value={value()}
        onChange={setValue}
        error={error()}
        inputMode="numeric"
      />
      <Button type="submit" variant="confirm" loading={save.isPending}>
        {t("common.save")}
      </Button>
    </form>
  );
}

export default function StaffEmails() {
  const qc = useQueryClient();
  const { can } = useMembership();
  const key = () => tenantKey("staff-emails");
  const emails = createQuery(() => ({
    queryKey: key(),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/staff-emails", { params: { header: tenantHeader() } })),
  }));
  const change = createMutation(() => ({
    scope: { id: "staff-emails" },
    mutationFn: (v: { id: string; change: Change }) =>
      unwrap(
        api.PATCH("/admin/v1/staff-emails/{id}", {
          params: { header: tenantHeader(), path: { id: v.id } },
          body: v.change,
        }),
      ),
    onSuccess: (saved) =>
      qc.setQueryData<Emails>(
        key(),
        (old) =>
          old && {
            ...old,
            items: old.items.map((m) => (m.member_id === saved.member_id ? saved : m)),
          },
      ),
    onError: (err) =>
      showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") }),
  }));
  const limit = () => emails.data?.low_stock_limit ?? null;

  return (
    <>
      <PageHeader title={t("nav.staffEmails")} description={t("staffEmails.lead")} />
      <QueryState query={emails}>{() => null}</QueryState>
      <Show when={emails.data}>
        <div class="flex max-w-3xl flex-col gap-4">
          <Card padding="none">
            <table class={tableClass}>
              <thead>
                <tr>
                  <Th>{t("staff.person")}</Th>
                  <Th>{t("staffEmails.newOrder")}</Th>
                  <Th>{t("staffEmails.lowStock")}</Th>
                </tr>
              </thead>
              <tbody>
                <Index each={emails.data?.items}>
                  {(m) => (
                    <tr>
                      <td class={tdClass}>
                        <span class="font-semibold wrap-anywhere text-heading">{m().email}</span>
                        <Show when={m().user_id === claims()?.sub}>
                          <span class="text-sm text-muted-foreground"> ({t("staff.you")})</span>
                        </Show>
                      </td>
                      <td class={tdClass}>
                        <Toggle
                          hideLabel
                          label={`${t("staffEmails.newOrder")}: ${m().email}`}
                          checked={m().new_order}
                          onChange={(new_order) =>
                            change.mutate({ id: m().member_id, change: { new_order } })
                          }
                        />
                      </td>
                      <td class={tdClass}>
                        <Toggle
                          hideLabel
                          label={`${t("staffEmails.lowStock")}: ${m().email}`}
                          checked={m().low_stock}
                          onChange={(low_stock) =>
                            change.mutate({ id: m().member_id, change: { low_stock } })
                          }
                        />
                      </td>
                    </tr>
                  )}
                </Index>
              </tbody>
            </table>
          </Card>
          <Card title={t("staffEmails.lowStock")} description={t("staffEmails.lowStockDesc")}>
            <Show
              when={can("admin")}
              fallback={
                <Alert tone="info">
                  {limit() === null
                    ? t("staffEmails.noLimit")
                    : t("staffEmails.limitIs", { limit: limit() ?? "" })}
                </Alert>
              }
            >
              <LimitForm
                limit={limit()}
                onSaved={() => qc.invalidateQueries({ queryKey: key() })}
              />
            </Show>
          </Card>
        </div>
      </Show>
    </>
  );
}
