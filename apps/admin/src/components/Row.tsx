import { buttonClass, Checkbox, Icon, Menu, type MenuItem } from "@platform/ui";
import type { JSX } from "solid-js";
import { t } from "../i18n/index.ts";

export const rowTitleClass =
  "wrap-anywhere text-left font-semibold text-heading after:absolute after:inset-0 hover:text-accent-700 hover:underline";

export function RowButton(props: { onClick: () => void; children: JSX.Element }) {
  return (
    <button type="button" class={rowTitleClass} onClick={() => props.onClick()}>
      {props.children}
    </button>
  );
}

export function RowMenu(props: { name: string; items: readonly MenuItem[] }) {
  return (
    <Menu
      triggerLabel={t("common.moreFor", { name: props.name })}
      triggerClass={`relative z-10 ${buttonClass({ category: "tertiary", iconOnly: true })}`}
      trigger={<Icon name="ellipsis_v" />}
      items={props.items}
    />
  );
}

export function SelectAll(props: {
  label: string;
  rows: number;
  chosen: number;
  onChange: (all: boolean) => void;
}) {
  return (
    <Checkbox
      label={<span class="sr-only">{props.label}</span>}
      checked={props.chosen === props.rows}
      indeterminate={props.chosen > 0 && props.chosen < props.rows}
      onChange={props.onChange}
    />
  );
}
