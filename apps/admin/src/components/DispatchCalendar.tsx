import {
  Alert,
  Button,
  Card,
  Checkbox,
  controlClass,
  Dialog,
  FieldGroup,
  FormGroup,
  SelectField,
  showToast,
} from "@platform/ui";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createSignal, createUniqueId, For, Show } from "solid-js";
import { formatDate, locale, t } from "../i18n/index.ts";
import { shopDay } from "../lib/analytics.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { daysBetween, type HolidayCountry, holidayYears, publicHolidays } from "../lib/dispatch.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { ApiProblem } from "./CheckoutSettings.tsx";
import { DateInput } from "./DateInput.tsx";
import { QueryState } from "./Page.tsx";

type Calendar = Schemas["DispatchCalendar"];
const WEEK = [1, 2, 3, 4, 5, 6, 7];
const SHOWN_DAYS = 3;
const MONDAY_FIRST_MONTH = "2024-01";

const said = (iso: string, options: Intl.DateTimeFormatOptions) =>
  new Intl.DateTimeFormat(locale(), { ...options, timeZone: "UTC" }).format(new Date(iso));
const weekday = (n: number, style: "long" | "short") =>
  said(`${MONDAY_FIRST_MONTH}-0${n}`, { weekday: style });
const fullDay = (iso: string) =>
  said(iso, { weekday: "short", day: "numeric", month: "short", year: "numeric" });

export function DispatchCalendar() {
  const { can } = useMembership();
  const [editing, setEditing] = createSignal(false);
  const calendar = createQuery(() => ({
    queryKey: tenantKey("dispatch-calendar"),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/dispatch-calendar", { params: { header: tenantHeader() } })),
  }));
  const ahead = (c: Calendar) => c.closed_days.filter((day) => day >= shopDay(new Date()));
  const closed = (c: Calendar) => {
    const days = ahead(c);
    const next = days.slice(0, SHOWN_DAYS).map(formatDate).join(" · ");
    if (!next) return t("dispatch.neverClosed");
    const more = days.length - SHOWN_DAYS;
    return more > 0 ? `${next} ${t("dispatch.andMore", { count: more })}` : next;
  };
  return (
    <Card
      class="mt-6"
      labelledBy="dispatch-days"
      title={t("dispatch.title")}
      description={t("dispatch.lead")}
      actions={
        <Show when={can("admin") && calendar.data}>
          <Button aria-label={t("dispatch.edit")} onClick={() => setEditing(true)}>
            {t("common.edit")}
          </Button>
        </Show>
      }
    >
      <QueryState query={calendar}>
        {(c) => (
          <dl class="grid gap-x-6 gap-y-3 @2xl:grid-cols-3 [&_dt]:text-sm [&_dt]:text-muted-foreground">
            <div>
              <dt>{t("dispatch.weekdays")}</dt>
              <dd>{c.weekdays.map((n) => weekday(n, "short")).join(", ")}</dd>
            </div>
            <div>
              <dt>{t("dispatch.cutoff")}</dt>
              <dd>{c.cutoff?.slice(0, 5) ?? t("dispatch.noCutoff")}</dd>
            </div>
            <div>
              <dt>{t("dispatch.closed")}</dt>
              <dd>{closed(c)}</dd>
            </div>
          </dl>
        )}
      </QueryState>
      <Show when={editing() && calendar.data}>
        {(c) => <CalendarDialog calendar={c()} onClose={() => setEditing(false)} />}
      </Show>
    </Card>
  );
}

function CalendarDialog(props: { calendar: Calendar; onClose: () => void }) {
  const qc = useQueryClient();
  const formId = createUniqueId();
  const cutoffId = createUniqueId();
  const listId = createUniqueId();
  const today = shopDay(new Date());
  const years = holidayYears(today);
  const [weekdays, setWeekdays] = createSignal(props.calendar.weekdays);
  const [cutoff, setCutoff] = createSignal(props.calendar.cutoff?.slice(0, 5) ?? "");
  const [closed, setClosed] = createSignal(props.calendar.closed_days.filter((d) => d >= today));
  const [from, setFrom] = createSignal("");
  const [to, setTo] = createSignal("");
  const [country, setCountry] = createSignal<HolidayCountry>(locale() === "sk" ? "SK" : "CZ");
  const [year, setYear] = createSignal(String(years[0]));
  const [error, setError] = createSignal<"dispatch.noWeekday" | "dispatch.badPeriod">();
  let list: HTMLUListElement | undefined;

  const add = (days: string[]) =>
    setClosed([...new Set([...closed(), ...days])].filter((d) => d >= today).sort());
  const addPeriod = () => {
    const days = daysBetween(from(), to());
    setError(days ? undefined : "dispatch.badPeriod");
    if (!days) return false;
    add(days);
    setFrom("");
    setTo("");
    return true;
  };
  const remove = (day: string, index: number) => {
    setClosed(closed().filter((d) => d !== day));
    const buttons = list?.querySelectorAll("button");
    (buttons?.[Math.min(index, buttons.length - 1)] ?? list)?.focus();
  };
  const save = createMutation(() => ({
    mutationFn: async (body: Calendar) => {
      const key = tenantKey("dispatch-calendar");
      const saved = await unwrap(
        api.PUT("/admin/v1/dispatch-calendar", { params: { header: tenantHeader() }, body }),
      );
      return { key, saved };
    },
    onSuccess: ({ key, saved }) => {
      qc.setQueryData(key, saved);
      props.onClose();
      showToast({ title: t("common.saved"), closeLabel: t("common.close") });
    },
  }));

  return (
    <Dialog
      open
      onOpenChange={(open) => !open && !save.isPending && props.onClose()}
      title={t("dispatch.title")}
      footer={
        <>
          <Button onClick={() => props.onClose()}>{t("common.cancel")}</Button>
          <Button type="submit" form={formId} variant="confirm" loading={save.isPending}>
            {t("common.save")}
          </Button>
        </>
      }
    >
      <form
        id={formId}
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          if ((from() || to()) && !addPeriod()) return;
          if (!weekdays().length) return setError("dispatch.noWeekday");
          setError(undefined);
          save.mutate({
            weekdays: weekdays(),
            cutoff: cutoff() || null,
            closed_days: closed(),
          });
        }}
      >
        <fieldset disabled={save.isPending} class="flex flex-col gap-5">
          <FieldGroup legend={t("dispatch.weekdays")}>
            <div class="grid grid-cols-2 gap-x-4 gap-y-2 sm:grid-cols-4">
              <For each={WEEK}>
                {(n) => (
                  <Checkbox
                    label={weekday(n, "long")}
                    checked={weekdays().includes(n)}
                    onChange={(on) =>
                      setWeekdays(WEEK.filter((d) => (d === n ? on : weekdays().includes(d))))
                    }
                  />
                )}
              </For>
            </div>
            <FormGroup
              label={t("dispatch.cutoff")}
              for={cutoffId}
              description={t("dispatch.cutoffHint")}
            >
              <input
                id={cutoffId}
                type="time"
                class={`${controlClass} max-w-40`}
                value={cutoff()}
                aria-describedby={`${cutoffId}-desc`}
                onChange={(e) => setCutoff(e.currentTarget.value)}
              />
            </FormGroup>
          </FieldGroup>
          <FieldGroup legend={t("dispatch.closed")} description={t("dispatch.closedHint")}>
            <div class="flex flex-wrap items-end gap-3">
              <DateInput label={t("dispatch.from")} value={from()} min={today} onChange={setFrom} />
              <DateInput
                label={t("dispatch.to")}
                value={to()}
                min={from() || today}
                onChange={setTo}
              />
              <Button icon="plus" onClick={addPeriod}>
                {t("dispatch.addDays")}
              </Button>
            </div>
            <div class="flex flex-wrap items-end gap-3">
              <SelectField
                class="w-40"
                label={t("dispatch.holidays")}
                value={country()}
                options={[
                  { value: "CZ", label: t("dispatch.czech") },
                  { value: "SK", label: t("dispatch.slovak") },
                ]}
                onChange={(value) => setCountry(value === "SK" ? "SK" : "CZ")}
              />
              <SelectField
                class="w-40"
                label={t("dispatch.year")}
                value={year()}
                options={years.map((y) => ({ value: String(y), label: String(y) }))}
                onChange={setYear}
              />
              <Button icon="plus" onClick={() => add(publicHolidays(country(), Number(year())))}>
                {t("dispatch.addHolidays")}
              </Button>
            </div>
            <p id={listId} role="status" class="text-sm font-semibold text-heading">
              {closed().length
                ? t("dispatch.closedCount", { count: closed().length })
                : t("dispatch.neverClosed")}
            </p>
            <ul
              ref={list}
              tabIndex={-1}
              aria-labelledby={listId}
              class="grid gap-x-6 empty:hidden sm:grid-cols-2"
            >
              <For each={closed()}>
                {(day, index) => (
                  <li class="flex items-center justify-between gap-2 border-b border-border py-1">
                    <span class="figures">{fullDay(day)}</span>
                    <Button
                      category="tertiary"
                      size="small"
                      iconOnly
                      icon="remove"
                      aria-label={t("dispatch.removeDay", { day: fullDay(day) })}
                      onClick={() => remove(day, index())}
                    />
                  </li>
                )}
              </For>
            </ul>
          </FieldGroup>
          <Show when={error()}>
            {(key) => (
              <Alert tone="error" live>
                {t(key())}
              </Alert>
            )}
          </Show>
          <ApiProblem error={save.error} />
        </fieldset>
      </form>
    </Dialog>
  );
}
