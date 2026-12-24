import { TOKEN_GROUPS, TOKEN_KEY } from "@platform/theme-kit";

export const LOOK_PREVIEW_PATH = "/_p/look-preview.js";
export const LOOK_PREVIEW_TAG = `<script src="${LOOK_PREVIEW_PATH}" async></script>`;

const groups = Object.entries(TOKEN_GROUPS).map(
  ([group, { variable, value }]) => `[${JSON.stringify(group)}, "--${variable}-", ${value}]`,
);

export const lookPreviewScript = (adminOrigin: string) => `(() => {
  const admin = ${JSON.stringify(adminOrigin)};
  const groups = [${groups.join(", ")}];
  addEventListener("message", ({ origin, source, data }) => {
    if (origin !== admin || source !== parent || data?.type !== "look-preview") return;
    for (const [group, prefix, allowed] of groups)
      for (const [key, value] of Object.entries(data.tokens?.[group] ?? {}))
        if (${TOKEN_KEY}.test(key) && typeof value === "string" && allowed.test(value))
          document.documentElement.style.setProperty(prefix + key, value);
  });
  const stay = (e, address) => {
    const to = new URL(address, location.href);
    if (to.origin !== location.origin || to.pathname.startsWith("/_p/checkout")) e.preventDefault();
  };
  addEventListener("click", (e) => {
    const link = e.target.closest?.("a[href]");
    if (link) stay(e, link.href);
  }, true);
  addEventListener("submit", (e) => stay(e, e.target.getAttribute("action") ?? ""), true);
  parent.postMessage({ type: "look-preview-ready" }, admin);
})();
`;
