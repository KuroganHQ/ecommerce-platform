import type { Tone } from "@platform/ui";
import { createQuery } from "@tanstack/solid-query";
import { type TextKey, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "./api.ts";
import { tenantKey } from "./me.ts";

export type Module = Schemas["ModuleState"];
export type Field = Schemas["Field"];
export type Action = "change" | "check" | "switchOn" | "switchOff" | "disconnect";

export function useModules() {
  return createQuery(() => ({
    queryKey: tenantKey("modules"),
    queryFn: () => unwrap(api.GET("/admin/v1/modules", { params: { header: tenantHeader() } })),
  }));
}

export const useStripe = () =>
  createQuery(() => ({
    queryKey: tenantKey("stripe"),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/payments/stripe", { params: { header: tenantHeader() } })),
  }));

const text = (key: string) => t(key as TextKey);

export const carrierName = (key: string) => text(`modules.${key}_name`);
export const hasAccount = (m: Module) => m.fields.length > 0;
export const nameOf = (m: Module) =>
  hasAccount(m) ? carrierName(m.key) : text(`paymentKinds.${m.key}`);
export const aboutOf = (m: Module) =>
  text(
    hasAccount(m) ? `modules.${m.key}_${sells(m) ? "open_" : ""}about` : `payments.about_${m.key}`,
  );
const partOf = (f: Field) => (f.group ? f.key.slice(f.group.length + 1) : f.key);
export const labelOf = (m: Module, f: Field) => text(`modules.${m.key}_${partOf(f)}_label`);
export const helpOf = (m: Module, f: Field) => text(`modules.${m.key}_${partOf(f)}_help`);

export function refusedPart(m: Module): string {
  const part = m.check?.part ?? "";
  const field = m.fields.find((f) => f.key.toUpperCase() === part);
  return field ? labelOf(m, field) : part;
}

const sells = (m: Module) => m.group === "payment" && m.open_to_customers;
const WHEN_IT_SELLS: Record<string, string> = {
  then_on: "open_on",
  then_ready: "open_ready",
  then_still: "open_still",
  then_failing: "open_still",
  offDesc: "open_offDesc",
};

const EACH_PROVIDERS_OWN = ["result_passed", "result_refused", "advice_refused"];
const WORDS_OF_PARTS: Record<string, string> = {
  BANK_TRANSFER: "no_transfers",
  ADDRESSES: "no_room",
  API_RIGHTS: "no_rights",
  GOID: "wrong_goid",
  GOID_NOT_PROVED: "goid_not_proved",
};

export const say = (m: Module, key: string, params?: Record<string, string>) => {
  if (m.group !== "payment") return t(`modules.${key}` as TextKey, params);
  if (EACH_PROVIDERS_OWN.includes(key)) {
    const words = WORDS_OF_PARTS[m.check?.part ?? ""];
    const own = words ? key.replace(/passed|refused/, words) : key;
    return t(`modules.${m.key}_${own}` as TextKey, params);
  }
  const said = (sells(m) && WHEN_IT_SELLS[key]) || key;
  return t(`modules.pay_${said}` as TextKey, params);
};

export function badges(m: Module): { tone: Tone; label: string }[] {
  const on = { tone: "success", label: t("modules.on") } as const;
  const off = { tone: "neutral", label: t("modules.off") } as const;
  if (!m.set_up) {
    const label = t("modules.notSetUp");
    return m.enabled ? [on, { tone: "error", label }] : [{ tone: "neutral", label }];
  }
  const state = m.enabled ? on : off;
  if (!m.can_check || m.check?.result === "passed") return [state];
  if (m.check?.result === "refused") return [state, { tone: "error", label: t("modules.refused") }];
  return [
    state,
    { tone: "warning", label: t(m.check ? "modules.unreachable" : "modules.notChecked") },
  ];
}

export function nextStep(m: Module): Action {
  if (!m.set_up || m.check?.result === "refused") return "change";
  if (m.check?.result !== "passed") return "check";
  return m.enabled ? "switchOff" : "switchOn";
}

export function otherSteps(m: Module): Action[] {
  const possible: Action[] = m.set_up ? ["check", "change", "disconnect"] : [];
  if (m.enabled) possible.unshift("switchOff");
  return possible.filter((action) => action !== nextStep(m));
}

type Values = Record<string, string>;
const valueIn = (values: Values, f: Field) => (values[f.key] ?? "").trim();
const together = (m: Module, f: Field) => m.fields.filter((other) => other.group === f.group);

export function fieldGroups(m: Module): { name: Field["group"]; fields: Field[] }[] {
  const names = [...new Set(m.fields.map((f) => f.group ?? null))];
  return names.map((name) => ({
    name,
    fields: m.fields.filter((f) => (f.group ?? null) === name),
  }));
}

export function keepsStored(m: Module, f: Field, typed: Values): boolean {
  if (!f.secret || !m.set_up) return false;
  if (!f.group) return true;
  return together(m, f).every(
    (other) =>
      other.secret ||
      (Boolean(m.settings[other.key]) && valueIn(typed, other) === m.settings[other.key]),
  );
}

const removed = (m: Module, f: Field, typed: Values) =>
  Boolean(f.group) &&
  together(m, f).some((other) => m.settings[other.key] && !valueIn(typed, other));

export function changedValues(m: Module, typed: Values): Values {
  const changed = (f: Field) => valueIn(typed, f) !== (m.settings[f.key] ?? "");
  const sent = m.fields.filter((f) => !f.group || together(m, f).some(changed));
  return Object.fromEntries(sent.map((f) => [f.key, typed[f.key] ?? ""]));
}

export function fieldProblem(m: Module, f: Field, typed: Values): string | undefined {
  const count = [...valueIn(typed, f)].length;
  const filled = (fields: Field[]) =>
    fields.some((other) => valueIn(typed, other) && !removed(m, other, typed));
  if (f.group && f === m.fields[0] && !filled(m.fields)) return t("modules.oneCurrency");
  if (removed(m, f, typed)) return undefined;
  if (!count) {
    if (keepsStored(m, f, typed)) return undefined;
    return f.required || (f.group && filled(together(m, f))) ? t("modules.missing") : undefined;
  }
  if (count >= f.min_length && count <= f.max_length) return undefined;
  return f.min_length === f.max_length
    ? t("modules.exactly", { length: f.min_length, count })
    : t("modules.between", { min: f.min_length, max: f.max_length, count });
}
