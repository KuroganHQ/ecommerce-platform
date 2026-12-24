import {
  Avatar,
  Badge,
  Breadcrumb,
  type BreadcrumbItem,
  Button,
  Drawer,
  EmptyState,
  Icon,
  type IconName,
  LoadingState,
  Menu,
  TooltipButton,
} from "@platform/ui";
import { A, useLocation, useNavigate } from "@solidjs/router";
import {
  createEffect,
  createMemo,
  createSignal,
  For,
  type JSX,
  Match,
  on,
  onCleanup,
  Show,
  Switch,
} from "solid-js";
import { LOCALES, type Locale, locale, setLocale, type TextKey, t } from "../i18n/index.ts";
import { queryClient, setTenantId } from "../lib/api.ts";
import { useMembership } from "../lib/me.ts";
import { locate, settingsOverview, visibleSections } from "../lib/nav.ts";
import { claims, signOut } from "../lib/session.ts";
import { setTheme, theme } from "../lib/theme.ts";
import { AdminSearch, SearchButton } from "./AdminSearch.tsx";
import { AssistantPanel, AssistantToggle } from "./assistant/Panel.tsx";
import { PlanWatch } from "./assistant/PlanWatch.tsx";
import { QueryState } from "./Page.tsx";

const SIDEBAR_KEY = "admin.sidebar";

const itemClass =
  "relative flex min-h-8 items-center gap-3 rounded-md px-2 py-1 text-sm text-foreground hover:bg-muted hover:text-heading";
// Pajamas super sidebar: selected item gets a grey wash, bold label and a blue marker bar.
const activeClass =
  "bg-selected font-semibold text-heading hover:bg-selected before:absolute before:top-1.5 before:bottom-1.5 " +
  "before:left-0.5 before:w-[3px] before:rounded-full before:bg-accent-600";

function NavLink(props: {
  href: string;
  label: TextKey;
  icon?: IconName;
  current?: boolean;
  expanded?: boolean;
  onClick?: () => void;
}) {
  const location = useLocation();
  const current = () =>
    props.current ? (location.pathname === props.href ? "page" : "true") : undefined;
  return (
    <a
      href={props.href}
      class={itemClass}
      classList={{ [activeClass]: props.current, "pl-9": !props.icon }}
      aria-current={current()}
      aria-expanded={props.expanded}
      onClick={() => props.onClick?.()}
    >
      <Show when={props.icon}>
        {(icon) => <Icon name={icon()} class="text-muted-foreground" />}
      </Show>
      <span class="truncate">{t(props.label)}</span>
    </a>
  );
}

function SidebarNav(props: { onPick: () => void }) {
  const { access } = useMembership();
  const location = useLocation();
  const here = createMemo(() => locate(location.pathname));
  const area = createMemo(() => here().area);
  const menu = createMemo(() => visibleSections(area(), access()));
  let nav: HTMLElement | undefined;

  let refocus = false;
  const keepFocus = () => {
    refocus = true;
  };
  createEffect(
    on(area, () => {
      if (refocus) nav?.querySelector<HTMLElement>("[aria-current]")?.focus();
      refocus = false;
    }),
  );

  return (
    <nav ref={nav} aria-label={t("nav.main")} class="flex min-h-0 flex-1 flex-col">
      <ul class="flex min-h-0 flex-1 flex-col gap-1 overflow-y-auto px-2 pt-1 pb-4">
        <Show when={area() === "settings"}>
          <li>
            <NavLink href="/" label="nav.backToShop" icon="arrow-left" onClick={keepFocus} />
          </li>
          <li>
            <NavLink
              href={settingsOverview.href}
              label={settingsOverview.label}
              icon="settings"
              current={here().page === settingsOverview}
              onClick={props.onPick}
            />
          </li>
        </Show>
        <For each={menu()}>
          {(section) => {
            const open = () => here().section?.id === section.id;
            const [first, ...rest] = section.pages;
            const named = first.label === section.label;
            const below = named ? rest : section.pages;
            const current = () => named && here().page === first;
            return (
              <li class="flex flex-col gap-0.5">
                <NavLink
                  href={first.href}
                  label={section.label}
                  icon={section.icon}
                  current={current()}
                  expanded={below.length > 0 ? open() : undefined}
                  onClick={() => (below.length === 0 || current()) && props.onPick()}
                />
                <Show when={below.length > 0 && open()}>
                  <ul class="flex flex-col gap-0.5">
                    <For each={below}>
                      {(page) => (
                        <li>
                          <NavLink
                            href={page.href}
                            label={page.label}
                            current={here().page === page}
                            onClick={props.onPick}
                          />
                        </li>
                      )}
                    </For>
                  </ul>
                </Show>
              </li>
            );
          }}
        </For>
      </ul>
      <Show when={area() === "shop"}>
        <div class="border-t border-border p-2">
          <NavLink
            href={settingsOverview.href}
            label="nav.settings"
            icon="settings"
            onClick={keepFocus}
          />
        </div>
      </Show>
    </nav>
  );
}

export function Shell(props: { children: JSX.Element }) {
  const { me, current } = useMembership();
  const navigate = useNavigate();
  const location = useLocation();
  const [drawerOpen, setDrawerOpen] = createSignal(false);
  const [searchOpen, setSearchOpen] = createSignal(false);
  let menuButton: HTMLButtonElement | undefined;
  const [sidebarOpen, setSidebarOpen] = createSignal(
    localStorage.getItem(SIDEBAR_KEY) !== "hidden",
  );

  const closeDrawer = () => setDrawerOpen(false);
  const onBack = () => {
    closeDrawer();
    setSearchOpen(false);
  };
  window.addEventListener("popstate", onBack);
  onCleanup(() => window.removeEventListener("popstate", onBack));

  const showSearch = (open: boolean) => {
    if (open) closeDrawer();
    setSearchOpen(open);
  };

  const toggleSidebar = (open: boolean) => {
    localStorage.setItem(SIDEBAR_KEY, open ? "shown" : "hidden");
    setSidebarOpen(open);
  };

  const switchTenant = (id: string) => {
    closeDrawer();
    setTenantId(id);
    queryClient.removeQueries({ queryKey: ["t"] });
    navigate("/");
  };

  const logout = async () => {
    await signOut();
    queryClient.clear();
    navigate("/login");
  };

  return (
    <>
      <QueryState query={me}>{() => null}</QueryState>
      <Show when={!me.isError && me.data}>
        {(data) => (
          <Switch>
            <Match when={data().memberships.length === 0}>
              <main class="mx-auto max-w-md p-8">
                <EmptyState
                  title={t("app.noAccessTitle")}
                  description={t("app.noAccessDesc")}
                  action={<Button onClick={logout}>{t("auth.signOut")}</Button>}
                />
              </main>
            </Match>
            <Match when={current()}>
              {(m) => {
                const shop = () => (
                  <div class="flex min-w-0 flex-1 items-center gap-2 text-left">
                    <Avatar name={m().name} shape="square" size={32} />
                    <span class="flex min-w-0 flex-col">
                      <span class="text-xs text-muted-foreground">{t("app.shop")}</span>
                      <span class="truncate text-sm font-semibold text-heading">{m().name}</span>
                    </span>
                  </div>
                );
                const sidebar = (withHide: boolean) => (
                  <div class="flex h-full flex-col gap-2">
                    <div class="flex h-12 shrink-0 items-center justify-between gap-2 px-3">
                      <A
                        href="/"
                        class="flex min-w-0 items-center gap-2 rounded-md font-semibold text-heading"
                        onClick={closeDrawer}
                      >
                        <span class="grid size-6 place-items-center rounded-md bg-primary text-primary-foreground">
                          <Icon name="package" size={14} />
                        </span>
                        <span class="truncate text-sm">{t("app.name")}</span>
                      </A>
                      <Show when={withHide}>
                        <TooltipButton
                          category="tertiary"
                          iconOnly
                          icon="sidebar"
                          aria-label={t("app.hideSidebar")}
                          tooltip={t("app.hideSidebar")}
                          onClick={() => toggleSidebar(false)}
                        />
                      </Show>
                    </div>
                    <div class="px-2">
                      <Show
                        when={data().memberships.length > 1}
                        fallback={<div class="flex rounded-md px-2 py-1.5">{shop()}</div>}
                      >
                        <Menu
                          triggerLabel={`${t("app.shop")}: ${m().name}`}
                          triggerClass="flex w-full items-center gap-2 rounded-md border border-border bg-background px-2 py-1.5 hover:bg-subtle"
                          placement="bottom-start"
                          trigger={
                            <>
                              {shop()}
                              <Icon name="chevron-down" class="text-muted-foreground" />
                            </>
                          }
                          items={data().memberships.map((x) => ({
                            label: x.name,
                            icon: x.tenant_id === m().tenant_id ? ("check" as const) : undefined,
                            onSelect: () => switchTenant(x.tenant_id),
                          }))}
                        />
                      </Show>
                    </div>
                    <div class="px-2">
                      <SearchButton onClick={() => showSearch(true)} />
                    </div>
                    <SidebarNav onPick={closeDrawer} />
                  </div>
                );
                const crumbs = (): BreadcrumbItem[] => {
                  const { area, section, page } = locate(location.pathname);
                  const items: BreadcrumbItem[] = [{ label: m().name, href: "/" }];
                  const link = (label: TextKey, href: string) =>
                    items.push({
                      label: t(label),
                      href: location.pathname === href ? undefined : href,
                    });
                  if (area === "settings") link("nav.settings", settingsOverview.href);
                  if (section && section.label !== page?.label)
                    items.push({ label: t(section.label) });
                  if (page && page !== settingsOverview) link(page.label, page.href);
                  return items;
                };
                return (
                  <div class="flex min-h-dvh bg-subtle">
                    <a
                      href="#main"
                      class="sr-only z-50 rounded-md bg-card px-3 py-2 focus:not-sr-only focus:fixed focus:top-2 focus:left-2"
                    >
                      {t("app.skip")}
                    </a>
                    <Show when={sidebarOpen()}>
                      <aside class="sticky top-0 hidden h-dvh w-sidebar shrink-0 md:block">
                        {sidebar(true)}
                      </aside>
                    </Show>
                    <Drawer
                      open={drawerOpen()}
                      onOpenChange={setDrawerOpen}
                      title={t("app.menu")}
                      hideTitle
                      closeLabel={t("common.close")}
                    >
                      {sidebar(false)}
                    </Drawer>
                    <AdminSearch
                      open={searchOpen()}
                      onOpenChange={showSearch}
                      fallbackFocus={() => menuButton}
                    />
                    <div class="flex min-w-0 flex-1 flex-col">
                      <header class="flex h-12 shrink-0 items-center gap-2 px-3 md:px-4">
                        <Button
                          ref={menuButton}
                          category="tertiary"
                          iconOnly
                          icon="hamburger"
                          class="md:hidden"
                          aria-label={t("app.menu")}
                          aria-expanded={drawerOpen()}
                          onClick={() => setDrawerOpen(true)}
                        />
                        <Show when={!sidebarOpen()}>
                          <TooltipButton
                            category="tertiary"
                            iconOnly
                            icon="sidebar"
                            class="hidden md:inline-flex"
                            aria-label={t("app.showSidebar")}
                            tooltip={t("app.showSidebar")}
                            onClick={() => toggleSidebar(true)}
                          />
                        </Show>
                        <div class="min-w-0 flex-1">
                          <Breadcrumb label={t("app.breadcrumb")} items={crumbs()} />
                        </div>
                        <AssistantToggle />
                        <Menu
                          triggerLabel={t("app.language")}
                          trigger={
                            <>
                              <Icon name="earth" class="text-muted-foreground" />
                              <span class="uppercase">{locale()}</span>
                            </>
                          }
                          items={LOCALES.map((l: Locale) => ({
                            label: t(`common.locale_${l}`),
                            icon: l === locale() ? ("check" as const) : undefined,
                            onSelect: () => setLocale(l),
                          }))}
                        />
                        <Menu
                          triggerLabel={t("app.accountMenu")}
                          trigger={
                            <>
                              <Avatar name={claims()?.email ?? "?"} size={24} />
                              <Icon name="chevron-down" size={14} class="text-muted-foreground" />
                            </>
                          }
                          header={
                            <span class="flex flex-col items-start gap-1.5">
                              <span class="break-all">
                                {t("auth.signedInAs", { email: claims()?.email ?? "" })}
                              </span>
                              <Badge>{t(`roles.${m().role}`)}</Badge>
                            </span>
                          }
                          items={[
                            {
                              label: t("nav.security"),
                              icon: "lock",
                              onSelect: () => navigate("/account/security"),
                            },
                            {
                              label: theme() === "dark" ? t("app.themeLight") : t("app.themeDark"),
                              icon: theme() === "dark" ? "sun" : "moon",
                              onSelect: () => setTheme(theme() === "dark" ? "light" : "dark"),
                            },
                            {
                              label: t("auth.signOut"),
                              icon: "power",
                              separatorBefore: true,
                              onSelect: () => void logout(),
                            },
                          ]}
                        />
                      </header>
                      <main
                        id="main"
                        tabindex="-1"
                        class="@container mx-0 mb-0 flex-1 border-border bg-background px-4 py-4 outline-none md:mr-2 md:mb-2 md:rounded-lg md:border md:px-6 md:py-5"
                        classList={{ "md:ml-2": !sidebarOpen() }}
                      >
                        {props.children}
                      </main>
                    </div>
                    <AssistantPanel />
                    <PlanWatch />
                  </div>
                );
              }}
            </Match>
            <Match when={true}>
              <LoadingState label={t("common.loading")} />
            </Match>
          </Switch>
        )}
      </Show>
    </>
  );
}
