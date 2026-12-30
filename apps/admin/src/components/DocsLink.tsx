import { linkClass } from "@platform/ui";
import { Show } from "solid-js";
import { t } from "../i18n/index.ts";
import { DEVELOPER_DOCS_URL } from "../lib/config.ts";

export const DocsLink = (props: { path: string }) => (
  <Show when={DEVELOPER_DOCS_URL}>
    <a href={`${DEVELOPER_DOCS_URL}${props.path}`} target="_blank" rel="noopener" class={linkClass}>
      {t("developers.docs")}
    </a>
  </Show>
);
