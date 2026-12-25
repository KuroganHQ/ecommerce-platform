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

/** The keys come from the server; `every_module_has_its_texts_in_the_admin` proves the texts exist. */
const text = (key: string) => t(key as TextKey);

export const carrierName = (key: string) => text(`modules.${key}_name`);
export const nameOf = (m: Module) =>
  m.group === "payment" ? text(`paymentKinds.${m.key}`) : carrierName(m.key);
export const aboutOf = (m: Module) =>
  text(m.group === "payment" ? `payments.about_${m.key}` : `modules.${m.key}_about`);
export const labelOf = (m: Module, f: Field) => text(`modules.${m.key}_${f.key}_label`);
export const helpOf = (m: Module, f: Field) => text(`modules.${m.key}_${f.key}_help`);

export function badges(m: Module): { tone: Tone; label: string }[] {
  const on = { tone: "success", label: t("modules.on") } as const;
  const off = { tone: "neutral", label: t("modules.off") } as const;
  const missing = { tone: "neutral", label: t("modules.notSetUp") } as const;
  if (!m.set_up) return m.enabled ? [on, missing] : [missing];
  const state = m.enabled ? on : off;
  if (!m.can_check || m.check?.result === "passed") return [state];
  if (m.check?.result === "refused") return [state, { tone: "error", label: t("modules.refused") }];
  return [
    state,
    { tone: "warning", label: t(m.check ? "modules.unreachable" : "modules.notChecked") },
  ];
}

export function actions(m: Module): { next: Action; others: Action[] } {
  const passed = m.check?.result === "passed";
  const next = (): Action => {
    if (!m.set_up) return "change";
    if (m.enabled) return "switchOff";
    if (passed) return "switchOn";
    return m.check?.result === "refused" ? "change" : "check";
  };
  const possible: Action[] = [
    ...(m.set_up ? (["check", "change"] as const) : []),
    ...(m.enabled ? (["switchOff"] as const) : []),
    ...(m.set_up ? (["disconnect"] as const) : []),
  ];
  return { next: next(), others: possible.filter((a) => a !== next()) };
}

export const keepsStored = (m: Module, f: Field) => f.secret && m.set_up;

export function fieldProblem(m: Module, f: Field, typed: string): string | undefined {
  const count = [...typed.trim()].length;
  if (!count) return f.required && !keepsStored(m, f) ? t("modules.missing") : undefined;
  if (count >= f.min_length && count <= f.max_length) return undefined;
  return f.min_length === f.max_length
    ? t("modules.exactly", { length: f.min_length, count })
    : t("modules.between", { min: f.min_length, max: f.max_length, count });
}
