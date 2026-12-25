import { TOKEN_GROUPS, TOKEN_KEY } from "@platform/theme-kit";

export const LOOK_PREVIEW_PATH = "/_p/look-preview.js";
export const LOOK_PREVIEW_TAG = `<script src="${LOOK_PREVIEW_PATH}" async></script>`;

const groups = Object.entries(TOKEN_GROUPS).map(
  ([group, { variable, value }]) => `[${JSON.stringify(group)}, "--${variable}-", ${value}]`,
);

const EDIT = `
  const LOCALE = /^\\/[a-z]{2}(-[A-Z]{2})?(?=\\/|$)/;
  let editing = false, clicks = 0, shop, asked, mark, over;
  const prefix = () => (LOCALE.exec(location.pathname) ?? [""])[0];
  const read = (path) =>
    fetch(prefix() + "/_p/public" + path).then((r) => (r.ok ? r.json() : undefined)).catch(() => undefined);
  const inShop = (path) => path.replace(LOCALE, "").replace(/\\/$/, "") || "/";
  const leadsTo = (a) => {
    const { origin, pathname } = new URL(a.href, location.href);
    return origin === location.origin ? inShop(pathname) : "";
  };
  const onThisPage = (a) => a.getAttribute("href").startsWith("#");
  const inMenu = (a) => shop && [...shop.menus.main, ...shop.menus.footer]
    .flatMap((entry) => [entry, ...entry.children])
    .some(({ href }) => new URL(href, location.href).href === a.href);

  const behind = (path) => {
    if (path.startsWith("/p/")) return { kind: "product", slug: path.slice(3) };
    if (path.startsWith("/c/")) return { kind: "category" };
    if (path.startsWith("/pages/")) return { kind: "page" };
    if (path === "/blog" || path.startsWith("/blog/")) return { kind: "post" };
    return { kind: "theme" };
  };
  const card = (el, main) => {
    for (let box = el; box !== main && !box.querySelector("h1"); box = box.parentElement) {
      const links = [box, ...box.querySelectorAll("a[href]")].filter((a) => a.matches("a[href]") && !a.closest("p"));
      const [path, another] = new Set(links.map(leadsTo).filter((to) => /^\\/(p|blog)\\/./.test(to)));
      if (another) return;
      if (path && (box.matches("article") || (box.matches("a, li") && box.querySelector("img")))) return [behind(path), box];
      if (box.matches("section")) return;
    }
  };
  const inSection = (el, link) => {
    const jump = link && onThisPage(link) && document.getElementById(link.hash.slice(1));
    const box = (jump || el).closest("main section");
    const id = box && (box.querySelector("h1") ? "hero" : box.id);
    if (!id) return;
    if (jump) return [{ kind: "section", id, part: "heading" }, link];
    const heading = el.closest("h1, h2, h3");
    if (heading && heading === box.querySelector("h1, h2, h3")) return [{ kind: "section", id, part: "heading" }, heading];
    for (const [part, tags] of [["image", "img, picture"], ["button", "a, button"], ["text", "p"]])
      if (el.closest(tags)) return [{ kind: "section", id, part }, el.closest(tags)];
    return [{ kind: "section", id }, box];
  };
  const placeOf = (el) => {
    const main = el.closest("main"), link = el.closest("a[href]");
    if (main) {
      const here = inShop(location.pathname);
      const found = card(el, main) ?? (here === "/" && inSection(el, link));
      if (found) return found;
      return link && el.closest("nav") ? [behind(leadsTo(link)), link] : [behind(here), el];
    }
    const leaves = link && !onThisPage(link);
    const control = el.closest("header, footer") ? "[popovertarget]" : "a, button, input, select, textarea, label";
    if (!leaves && el.closest(control)) return;
    if (!leaves) return [{ kind: el.textContent.trim() === shop?.name ? "logo" : "theme" }, el];
    if (leadsTo(link) === "/" && !link.closest("li")) return [{ kind: "logo" }, link];
    return [inMenu(link) ? { kind: "menu" } : behind(leadsTo(link)), link];
  };

  const point = async (el) => {
    const click = ++clicks;
    await asked;
    let [place] = placeOf(el) ?? [];
    if (place?.kind === "product") {
      const page = await read("/pages/product/" + place.slug);
      place = page ? { kind: "product", id: page.product.id } : { kind: "theme" };
    }
    if (place && click === clicks) parent.postMessage({ type: "edit-place", place, locale: prefix().slice(1) }, admin);
  };
  const outline = () => {
    const [place, box] = (editing && over && placeOf(over)) || [];
    mark.togglePopover(false);
    if (!place || place.kind === "theme") return;
    const { left, top, width, height } = box.getBoundingClientRect();
    Object.assign(mark.style, { left: left + "px", top: top + "px", width: width + "px", height: height + "px" });
    mark.togglePopover(true);
  };
  const follow = (e) => {
    over = e.target;
    outline();
  };
  const edit = (on) => {
    editing = on;
    if (on && !mark) {
      asked = read("/shop").then((data) => { shop = data; });
      mark = document.createElement("div");
      mark.dataset.editMark = "";
      mark.popover = "manual";
      mark.style.cssText = "position:fixed;margin:0;padding:0;border:2px solid #1f75cb;outline:2px solid #fff;background:none;box-sizing:border-box;pointer-events:none;overflow:visible";
      document.body.append(mark);
      addEventListener("pointerover", follow);
      addEventListener("focusin", follow);
      addEventListener("scroll", outline, true);
    }
    mark?.togglePopover(false);
  };
  const show = ({ texts, locale, marketLocale }) => {
    if (inShop(location.pathname) !== "/" || (prefix().slice(1) || marketLocale) !== locale) return;
    for (const { id, part, text } of texts) {
      const box = id === "hero" ? document.querySelector("main h1")?.closest("section") : document.getElementById(id);
      const el = {
        heading: box?.querySelector("h1, h2, h3"),
        text: box?.querySelector("p"),
        button: [...(box?.querySelectorAll("a[href]") ?? [])].find((a) => !onThisPage(a)),
      }[part];
      if (el && !el.childElementCount && text.length <= 300) el.textContent = text;
    }
  };
`;

export const lookPreviewScript = (adminOrigin: string) => `(() => {
  const admin = ${JSON.stringify(adminOrigin)};
  const groups = [${groups.join(", ")}];
${EDIT}
  addEventListener("message", ({ origin, source, data }) => {
    if (origin !== admin || source !== parent) return;
    if (data?.type === "edit-mode") return edit(data.on === true);
    if (data?.type === "edit-text") return show(data);
    if (data?.type !== "look-preview") return;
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
    if (editing && placeOf(e.target)) {
      e.preventDefault();
      e.stopImmediatePropagation();
      return point(e.target);
    }
    const link = e.target.closest?.("a[href]");
    if (link) stay(e, link.href);
  }, true);
  addEventListener("submit", (e) => stay(e, e.target.getAttribute("action") ?? ""), true);
  parent.postMessage({ type: "look-preview-ready" }, admin);
})();
`;
