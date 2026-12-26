import { Card } from "@platform/ui";
import { A } from "@solidjs/router";
import { For } from "solid-js";
import { t } from "../i18n/index.ts";
import type { Role } from "../lib/api.ts";
import { useMembership } from "../lib/me.ts";

export function NextSteps() {
  const { can } = useMembership();
  const steps: { href: string; label: () => string; min: Role }[] = [
    { href: "/categories", label: () => t("dashboard.stepCategories"), min: "staff" },
    { href: "/products/new", label: () => t("dashboard.stepProducts"), min: "staff" },
    { href: "/staff", label: () => t("dashboard.stepStaff"), min: "admin" },
    { href: "/account/security", label: () => t("dashboard.stepSecurity"), min: "staff" },
  ];
  return (
    <Card labelledBy="next-steps" title={t("dashboard.nextSteps")} padding="none">
      <ol class="flex flex-col">
        <For each={steps.filter((s) => can(s.min))}>
          {(s, i) => (
            <li class="border-b border-border last:border-b-0">
              <A
                href={s.href}
                class="flex min-h-row items-center gap-3 px-4 py-2.5 text-sm -outline-offset-3 hover:bg-subtle sm:px-5"
              >
                <span class="figures grid size-7 shrink-0 place-items-center rounded-full bg-accent-50 text-xs font-bold text-accent-700">
                  {i() + 1}
                </span>
                <span class="font-semibold text-heading">{s.label()}</span>
              </A>
            </li>
          )}
        </For>
      </ol>
    </Card>
  );
}
