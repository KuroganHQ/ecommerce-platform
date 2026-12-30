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
  const spoken = () => prefix().slice(1);
  const read = (path) =>
    fetch(prefix() + "/_p/public" + path).then((r) => (r.ok ? r.json() : undefined)).catch(() => undefined);
  const inShop = (path) => path.replace(LOCALE, "").replace(/\\/$/, "") || "/";
  const leadsTo = (a) => {
    const { origin, pathname } = new URL(a.href, location.href);
    return origin === location.origin ? inShop(pathname) : "";
  };
  const onThisPage = (a) => a.getAttribute("href").startsWith("#");
  const squash = (text) => text.replace(/\\s+/g, " ").trim();
  const entriesAt = (a) => {
    const words = squash(a.textContent);
    return ["main", "footer"].flatMap((menu) => {
      const top = shop?.menus[menu] ?? [];
      return top.flatMap((entry, i) => [
        { ...entry, menu, at: [i], of: [top.length] },
        ...entry.children.map((child, j) => ({ ...child, menu, at: [i, j], of: [top.length, entry.children.length] })),
      ]);
    }).filter(({ href }) => new URL(href, location.href).href === a.href)
      .map((entry) => ({ ...entry, words, fits: squash(entry.label) === words }));
  };
  const entryOf = (a) => {
    const entries = entriesAt(a);
    if (!entries.length) return;
    const named = entries.filter(({ fits }) => fits);
    const near = a.closest("footer") ? "footer" : "main";
    const known = named.length ? named : entries;
    const { menu, at, of, words } = known.find((entry) => entry.menu === near) ?? known[0];
    return named.length === 1 ? { kind: "menu", menu, at, of, words } : { kind: "menu", menu };
  };

  const behind = (path) => {
    if (path.startsWith("/p/")) return { kind: "product", slug: path.slice(3) };
    if (path.startsWith("/c/")) return { kind: "category" };
    if (path.startsWith("/pages/")) return { kind: "page", slug: path.slice(7) };
    if (path.startsWith("/blog/")) return { kind: "post", slug: path.slice(6) };
    if (path === "/blog") return { kind: "post" };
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
    const box = (jump || el).closest("main section[id], main section:has(h1)");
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
      const page = here.startsWith("/pages/") && behind(here);
      const found = card(el, main) ?? ((here === "/" || page) && inSection(el, link));
      if (found && page && found[0].kind === "section") return [{ ...page, section: found[0].id, at: found[0].part }, found[1]];
      if (found) return found;
      return link && el.closest("nav") ? [behind(leadsTo(link)), link] : [behind(here), el];
    }
    const leaves = link && !onThisPage(link);
    const control = el.closest("header, footer") ? "[popovertarget]" : "a, button, input, select, textarea, label";
    if (!leaves && el.closest(control)) return;
    if (!leaves) return [{ kind: el.textContent.trim() === shop?.name ? "logo" : "theme" }, el];
    if (leadsTo(link) === "/" && !link.closest("li") && !entriesAt(link).some(({ fits }) => fits)) return [{ kind: "logo" }, link];
    return [entryOf(link) ?? behind(leadsTo(link)), link];
  };

  const has = (el, words) => words.length > 0 && words.every((text) => squash(text) && squash(el.textContent).includes(squash(text)));
  const is = (el, text) => squash(text) !== "" && squash(el.textContent) === squash(text);
  const shows = {
    heading: (el, { text }) => is(el, text),
    rich_text: (el, { html }) => is(el, new DOMParser().parseFromString(html, "text/html").body.textContent),
    image: (el) => el.querySelector("img"),
    button: (el, { label }) => has(el, [label]),
    product_grid: (el, { products }) => has(el, products.map(({ name }) => name)),
    faq: (el, { items }) => has(el, items.map(({ question }) => question)),
  };
  const blockAt = (el, main, blocks) => {
    for (let box = el; box !== main && !box.parentElement.querySelector("h1"); box = box.parentElement) {
      const all = [...box.parentElement.children];
      if (all.length === blocks.length && blocks.every((block, i) => shows[block.type]?.(all[i], block))) return all.indexOf(box);
    }
  };
  const inPage = async (el, place) => {
    const picture = el.closest("img, picture");
    const main = el.closest("main");
    if (behind(inShop(location.pathname)).slug !== place.slug || !main || el.closest("nav")) return { ...place, part: picture ? "image" : "title" };
    if (el.closest("h1") && !place.section) return { ...place, part: "title" };
    const { blocks = [] } = (await read((place.kind === "page" ? "/pages/cms/" : "/pages/blog/") + place.slug)) ?? {};
    const block = blockAt(el, main, blocks);
    if (block !== undefined) return { ...place, block, of: blocks.length };
    if (place.section) return place;
    return picture ? { ...place, part: "image" } : place;
  };

  const where = (el) => {
    const top = document.querySelector("header"), main = document.querySelector("main"), bottom = document.querySelector("footer");
    if (top?.contains(el)) return "header";
    if (bottom?.contains(el)) return "footer";
    const after = (one, other) => one && other && one.compareDocumentPosition(other) & Node.DOCUMENT_POSITION_FOLLOWING;
    if (!main?.contains(el)) return after(top, el) && after(el, bottom) && !el.closest("[popover]") ? "strip" : "other";
    const here = inShop(location.pathname);
    if (here === "/") return "home";
    const kinds = { p: "product", c: "category", pages: "page", blog: "blog", search: "search" };
    return kinds[here.split("/")[1]] ?? "other";
  };
  const point = async (el) => {
    const click = ++clicks;
    await asked;
    let [place] = placeOf(el) ?? [];
    if (place?.kind === "product") {
      const page = await read("/pages/product/" + place.slug);
      place = page ? { kind: "product", id: page.product.id } : { kind: "theme" };
    }
    if (place?.slug) place = await inPage(el, place);
    if (place?.kind === "theme") place = { kind: "theme", where: where(el) };
    if (place && click === clicks) parent.postMessage({ type: "edit-place", place, locale: spoken() }, admin);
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
  const again = ({ from, to }) => {
    const moved = to !== from && inShop(location.pathname) === from && /^\\/(pages|blog)\\/[a-z0-9-]+$/.test(to);
    if (!moved) return location.reload();
    location.replace(prefix() + to);
  };
  const inParagraphs = (first, text) => {
    const [, ...rest] = [...first.parentElement.children].filter((el) => el.localName === "p");
    for (const el of rest) el.remove();
    const shown = text.split("\\n").map((line) => line.trim()).filter(Boolean).map((line) => {
      const el = first.cloneNode();
      el.textContent = line;
      return el;
    });
    first.replaceWith(...shown);
  };
  const parsed = (then) =>
    document.readyState === "loading" ? addEventListener("DOMContentLoaded", then, { once: true }) : then();
  const show = ({ texts, marketLocale }) => {
    const here = inShop(location.pathname);
    for (const { id, part, text, locale, page = "/" } of texts) {
      if ((spoken() || marketLocale) !== locale || (here !== page && here !== id)) continue;
      const box = id === "hero" || id === here ? document.querySelector("main h1")?.closest("section, article, main") : document.getElementById(id);
      const el = {
        heading: box?.querySelector("h1, h2, h3"),
        text: box?.querySelector("p"),
        button: [...(box?.querySelectorAll("a[href]") ?? [])].find((a) => !onThisPage(a)),
      }[part];
      if (!el || el.childElementCount || [...text].length > 600) continue;
      if (part === "text" && box.id === id && id !== "hero") inParagraphs(el, text);
      else el.textContent = text;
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
    if (data?.type === "edit-text") return parsed(() => show(data));
    if (data?.type === "edit-reload") return again(data);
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
  parent.postMessage({ type: "look-preview-ready", path: location.pathname }, admin);
})();
`;
