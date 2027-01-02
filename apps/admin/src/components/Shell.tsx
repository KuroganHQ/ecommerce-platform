import {
  Avatar,
  Badge,
  Breadcrumb,
  type BreadcrumbItem,
  Button,
  buttonClass,
  Drawer,
  EmptyState,
  Icon,
  type IconName,
  LoadingState,
  Menu,
} from "@platform/ui";
import { A, useLocation, useNavigate } from "@solidjs/router";
import {
  createEffect,
  createMemo,
  createResource,
  createSignal,
  createUniqueId,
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
import { useMarkets, useTodo } from "../lib/queries.ts";
import { claims, signOut } from "../lib/session.ts";
import { signupStatus } from "../lib/signup.ts";
import { setTheme, theme } from "../lib/theme.ts";
import { todoRows, waitingCounts } from "../lib/todo.ts";
import { AuthLayout } from "../pages/Login.tsx";
import { AdminSearch, SearchButton } from "./AdminSearch.tsx";
import { AssistantPanel, AssistantToggle } from "./assistant/Panel.tsx";
import { PlanWatch } from "./assistant/PlanWatch.tsx";
import { CreateStore } from "./CreateStore.tsx";
import { QueryState } from "./Page.tsx";
import { PlanNotice } from "./Plan.tsx";

const SIDEBAR_KEY = "admin.sidebar";

const itemClass =
  "flex w-full items-center gap-3 rounded-md px-3 font-medium text-neutral-700 hover:bg-muted hover:text-heading";
const activeClass = "bg-nav-current font-semibold text-heading shadow-raised hover:bg-nav-current";

function useWaiting() {
  const { access } = useMembership();
  const location = useLocation();
  const todo = useTodo();
  createEffect(
    on(
      () => location.pathname,
      () => todo.isStale && !todo.isFetching && void todo.refetch(),
      { defer: true },
    ),
  );
  return createMemo(() =>
    waitingCounts(todo.data && !todo.isError ? todoRows(todo.data, access()) : []),
  );
}
type Waiting = ReturnType<ReturnType<typeof useWaiting>>;

function WaitingCount(props: { id: string; count: number; class: string }) {
  return (
    <span
      aria-hidden="true"
      class={`figures pointer-events-none absolute min-w-5.5 rounded-full bg-turn px-1.5 text-center text-xs font-bold text-turn-foreground ${props.class}`}
    >
      {props.count}
      <span id={props.id} class="sr-only">
        {t("app.waiting", { count: String(props.count) })}
      </span>
    </span>
  );
}

function NavLink(props: {
  href: string;
  label: TextKey;
  icon?: IconName;
  current?: boolean;
  expanded?: boolean;
  waiting?: number;
  onClick?: () => void;
}) {
  const location = useLocation();
  const countId = createUniqueId();
  const current = () =>
    props.current ? (location.pathname === props.href ? "page" : "true") : undefined;
  return (
    <div class="relative flex">
      <a
        href={props.href}
        class={itemClass}
        classList={{
          [activeClass]: props.current,
          "font-semibold text-heading": props.expanded,
          "min-h-10.5 max-md:min-h-control": props.icon !== undefined,
          "min-h-9 pl-11 max-md:min-h-control": props.icon === undefined,
          "pr-12": !!props.waiting,
        }}
        aria-current={current()}
        aria-expanded={props.expanded}
        aria-describedby={props.waiting ? countId : undefined}
        onClick={() => props.onClick?.()}
      >
        <Show when={props.icon}>{(icon) => <Icon name={icon()} size={20} />}</Show>
        <span class="min-w-0 py-1.5 leading-tight">{t(props.label)}</span>
      </a>
      <Show when={props.waiting}>
        {(count) => (
          <WaitingCount id={countId} count={count()} class="top-1/2 right-3 -translate-y-1/2" />
        )}
      </Show>
    </div>
  );
}

function SidebarNav(props: { waiting: Waiting; onPick: () => void; hide?: JSX.Element }) {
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
      <ul class="-mx-1 flex min-h-0 flex-1 flex-col gap-1 overflow-y-auto px-1 pt-1 pb-4">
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
                  waiting={props.waiting.section(section.id)}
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
                            waiting={props.waiting.page(page.href)}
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
      <div class="flex items-center gap-1 pt-2">
        <Show when={area() === "shop"}>
          <div class="flex-1">
            <NavLink
              href={settingsOverview.href}
              label="nav.settings"
              icon="settings"
              onClick={keepFocus}
            />
          </div>
        </Show>
        {props.hide}
      </div>
    </nav>
  );
}

const barSections: Record<string, TextKey | undefined> = {
  home: "nav.home",
  orders: "orders.title",
  products: "nav.products",
  store: "nav.design",
};
const barItemClass =
  "relative flex min-h-12 min-w-0 flex-auto flex-col items-center justify-center gap-0.5 rounded-md px-0.5 text-[0.75rem] leading-4 font-semibold";

function PhoneBar(props: {
  waiting: Waiting;
  menuOpen: boolean;
  menuRef: (el: HTMLButtonElement) => void;
  onMenu: () => void;
}) {
  const { access } = useMembership();
  const location = useLocation();
  const barId = createUniqueId();
  const open = () => locate(location.pathname).section?.id;
  const items = () => visibleSections("shop", access()).filter((s) => barSections[s.id]);
  return (
    <nav
      aria-label={t("nav.quick")}
      class="fixed inset-x-0 bottom-0 z-30 flex h-(--bottom-bar) items-center border-t border-border bg-background px-1.5 md:hidden"
    >
      <For each={items()}>
        {(section) => (
          <a
            href={section.pages[0].href}
            class={barItemClass}
            classList={{
              "text-accent-700": open() === section.id,
              "text-muted-foreground": open() !== section.id,
            }}
            aria-current={
              location.pathname === section.pages[0].href
                ? "page"
                : open() === section.id
                  ? "true"
                  : undefined
            }
            aria-describedby={
              props.waiting.section(section.id) ? `${barId}-${section.id}` : undefined
            }
          >
            <Icon name={section.icon} size={20} />
            <Show when={props.waiting.section(section.id)}>
              {(count) => (
                <WaitingCount
                  id={`${barId}-${section.id}`}
                  count={count()}
                  class="top-0 left-[calc(50%+0.25rem)]"
                />
              )}
            </Show>
            <span class="max-w-full truncate">{t(barSections[section.id] ?? section.label)}</span>
          </a>
        )}
      </For>
      <button
        ref={props.menuRef}
        type="button"
        class={`${barItemClass} text-muted-foreground`}
        aria-haspopup="dialog"
        aria-expanded={props.menuOpen}
        onClick={() => props.onMenu()}
      >
        <Icon name="hamburger" size={20} />
        <span class="max-w-full truncate">{t("nav.more")}</span>
      </button>
    </nav>
  );
}

export function Shell(props: { children: JSX.Element }) {
  const { me, current } = useMembership();
  const [signupOn] = createResource(
    () => me.data?.memberships.length === 0 || undefined,
    () => signupStatus().catch(() => undefined),
  );
  const navigate = useNavigate();
  const location = useLocation();
  const [drawerOpen, setDrawerOpen] = createSignal(false);
  const [searchOpen, setSearchOpen] = createSignal(false);
  let searchButton: HTMLButtonElement | undefined;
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
            <Match when={data().memberships.length === 0 && signupOn()}>
              {(signup) => (
                <AuthLayout title={t("signup.storeTitle")} lead={t("signup.storeLead")}>
                  <CreateStore signup={signup()} />
                  <Button category="tertiary" onClick={logout}>
                    {t("auth.signOut")}
                  </Button>
                </AuthLayout>
              )}
            </Match>
            <Match when={data().memberships.length === 0 && signupOn.state === "ready"}>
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
                const waiting = useWaiting();
                const markets = useMarkets();
                const shop = () => (
                  <>
                    <span
                      aria-hidden="true"
                      class="grid size-8.5 shrink-0 place-items-center rounded-md bg-primary font-bold text-primary-foreground uppercase"
                    >
                      {m().name.trim().charAt(0) || "?"}
                    </span>
                    <span class="truncate text-base font-bold tracking-tight text-heading">
                      {m().name}
                    </span>
                  </>
                );
                const shopClass = "flex w-full min-w-0 items-center gap-2.5 rounded-md p-2";
                const sidebar = (docked: boolean) => (
                  <div
                    class="flex h-full flex-col gap-3 px-3 py-3"
                    classList={{ "[&>:first-child]:w-[calc(100%-3rem)]": !docked }}
                  >
                    <Show
                      when={data().memberships.length > 1}
                      fallback={
                        <A href="/" class={shopClass} onClick={closeDrawer}>
                          {shop()}
                        </A>
                      }
                    >
                      <Menu
                        triggerLabel={`${t("app.shop")}: ${m().name}`}
                        triggerClass={`${shopClass} hover:bg-muted`}
                        placement="bottom-start"
                        trigger={
                          <>
                            {shop()}
                            <Icon name="chevron-down" class="ml-auto text-muted-foreground" />
                          </>
                        }
                        items={data().memberships.map((x) => ({
                          label: x.name,
                          icon: x.tenant_id === m().tenant_id ? ("check" as const) : undefined,
                          onSelect: () => switchTenant(x.tenant_id),
                        }))}
                      />
                    </Show>
                    <SidebarNav
                      waiting={waiting()}
                      onPick={closeDrawer}
                      hide={
                        <Show when={docked}>
                          <Button
                            category="tertiary"
                            iconOnly
                            icon="sidebar"
                            class="ml-auto"
                            tooltipPlacement="right"
                            aria-label={t("app.hideSidebar")}
                            onClick={() => toggleSidebar(false)}
                          />
                        </Show>
                      }
                    />
                  </div>
                );
                const crumbs = (): BreadcrumbItem[] => {
                  const { area, section, page } = locate(location.pathname);
                  if (page?.href !== location.pathname) return [];
                  const items: BreadcrumbItem[] = [];
                  if (page === settingsOverview) return [];
                  if (area === "settings")
                    items.push({ label: t("nav.settings"), href: settingsOverview.href });
                  if (section && section.label !== page.label)
                    items.push({ label: t(section.label) });
                  items.push({ label: t(page.label) });
                  return items;
                };
                return (
                  <div class="flex min-h-dvh bg-ground">
                    <a
                      href="#main"
                      class="sr-only z-50 rounded-md bg-card px-3 py-2 focus:not-sr-only focus:fixed focus:top-2 focus:left-2"
                    >
                      {t("app.skip")}
                    </a>
                    <Show when={sidebarOpen()}>
                      <aside
                        aria-label={t("app.menu")}
                        class="sticky top-0 hidden h-dvh w-sidebar shrink-0 md:block"
                      >
                        {sidebar(true)}
                      </aside>
                    </Show>
                    <Drawer
                      open={drawerOpen()}
                      onOpenChange={setDrawerOpen}
                      title={t("app.menu")}
                      hideTitle
                      closeLabel={t("common.close")}
                      returnFocus={() => menuButton}
                    >
                      {sidebar(false)}
                    </Drawer>
                    <AdminSearch
                      open={searchOpen()}
                      onOpenChange={showSearch}
                      fallbackFocus={() => searchButton}
                    />
                    <div class="@container flex min-w-0 flex-1 flex-col pb-(--bottom-bar)">
                      <header class="flex w-full max-w-330 shrink-0 items-center gap-2 px-4 pt-3 pb-1 md:px-8 md:pt-4">
                        <Show when={!sidebarOpen()}>
                          <Button
                            category="tertiary"
                            iconOnly
                            icon="sidebar"
                            class="-ml-2 hidden md:inline-flex"
                            aria-label={t("app.showSidebar")}
                            onClick={() => toggleSidebar(true)}
                          />
                        </Show>
                        <div class="mr-auto min-w-0 flex-1 md:max-w-115">
                          <SearchButton
                            ref={(el) => {
                              searchButton = el;
                            }}
                            onClick={() => showSearch(true)}
                          />
                        </div>
                        <Show when={markets.data?.shop_url}>
                          {(address) => (
                            <a
                              href={address()}
                              target="_blank"
                              rel="noopener"
                              class={buttonClass({}, "@max-4xl:w-control @max-4xl:px-0")}
                            >
                              <Icon name="external-link" />
                              <span class="@max-4xl:sr-only">{t("themes.viewShop")}</span>
                            </a>
                          )}
                        </Show>
                        <AssistantToggle />
                        <Menu
                          triggerLabel={t("app.language")}
                          trigger={
                            <>
                              <Icon name="earth" class="text-muted-foreground @max-2xl:hidden" />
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
                              <Avatar name={claims()?.email ?? "?"} size={32} />
                              <Icon
                                name="chevron-down"
                                size={14}
                                class="text-muted-foreground @max-2xl:hidden"
                              />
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
                        class="@container w-full max-w-330 flex-1 px-4 pt-4 pb-10 outline-none md:px-8"
                      >
                        <PlanNotice />
                        <Show when={crumbs().length > 1}>
                          <div class="mb-1.5">
                            <Breadcrumb label={t("app.breadcrumb")} items={crumbs()} />
                          </div>
                        </Show>
                        {props.children}
                      </main>
                    </div>
                    <PhoneBar
                      waiting={waiting()}
                      menuOpen={drawerOpen()}
                      menuRef={(el) => {
                        menuButton = el;
                      }}
                      onMenu={() => setDrawerOpen(true)}
                    />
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
