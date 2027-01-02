import {
  Alert,
  Badge,
  Button,
  Card,
  ConfirmDialog,
  Icon,
  LoadingState,
  linkClass,
  SelectField,
  showToast,
  TextField,
} from "@platform/ui";
import { A, useLocation, useNavigate } from "@solidjs/router";
import { createMutation, useQueryClient } from "@tanstack/solid-query";
import { createSignal, For, Match, onMount, Show, Switch } from "solid-js";
import { DocsLink } from "../components/DocsLink.tsx";
import { PageHeader, QueryState, showSection } from "../components/Page.tsx";
import { ErrorText, PlanLacks } from "../components/Plan.tsx";
import { CommitLine } from "../components/theme/Versions.tsx";
import { formatDateTime, plural, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { STATE_TONES, stateOf, useThemeGithub } from "../lib/theme-github.ts";
import { statusTone } from "../lib/themes.ts";
import NotFound from "./NotFound.tsx";

type Connection = Schemas["ThemeGithubConnection"];
type Repository = Schemas["ThemeGithubRepository"];

const RETURN = "/themes/github/return";
const header = () => ({ params: { header: tenantHeader() } });

function useStart() {
  return createMutation(() => ({
    mutationFn: (choose_repositories: boolean) =>
      unwrap(
        api.POST("/admin/v1/themes/github/start", { ...header(), body: { choose_repositories } }),
      ),
    onSuccess: ({ url }) => window.location.assign(url),
  }));
}

export default function ThemeGithub() {
  const { me, can, themeGithub } = useMembership();
  const qc = useQueryClient();
  const location = useLocation();
  const navigate = useNavigate();
  const state = useThemeGithub(themeGithub);
  const [repositories, setRepositories] = createSignal<readonly Repository[]>();
  const [refused, setRefused] = createSignal(false);

  const back = createMutation(() => ({
    mutationFn: (body: { state: string; code: string }) =>
      unwrap(api.POST("/admin/v1/themes/github/return", { ...header(), body })),
    onSuccess: (found) => {
      if (found.url) window.location.assign(found.url);
      else {
        setRepositories(found.repositories);
        setTimeout(() => showSection("github-choose"));
      }
    },
  }));
  onMount(() => {
    if (location.pathname !== RETURN) return;
    const said = new URLSearchParams(location.search);
    const [code, secret] = [said.get("code"), said.get("state")];
    navigate("/themes/github", { replace: true });
    if (code && secret) back.mutate({ code, state: secret });
    else setRefused(true);
  });
  const connected = (view: Schemas["ThemeGithubState"]) => {
    setRepositories(undefined);
    qc.setQueryData(tenantKey("theme-github"), view);
    setTimeout(() => showSection("github-connection"));
  };
  const leaving = () => back.isPending || Boolean(back.data?.url);

  return (
    <Show when={me.isPending || themeGithub()} fallback={<NotFound />}>
      <PageHeader
        title={t("themeGithub.title")}
        description={
          <>
            {t("themeGithub.description")} <DocsLink path="/themes/github/" />
          </>
        }
        back={{ href: "/themes", label: t("themes.title") }}
      />
      <div class="flex max-w-3xl flex-col gap-4">
        <PlanLacks feature="theme_code" />
        <Show when={refused()}>
          <Alert tone="warning" live>
            {t("themeGithub.refused")}
          </Alert>
        </Show>
        <Show when={back.isError}>
          <Alert tone="error">
            <ErrorText error={back.error} />
          </Alert>
        </Show>
        <Show when={!leaving()} fallback={<LoadingState label={t("themeGithub.returning")} />}>
          <Show
            when={repositories()}
            fallback={
              <Show
                when={state.data}
                fallback={<QueryState query={state}>{() => null}</QueryState>}
              >
                {(view) => (
                  <Show when={view().connection} fallback={<ConnectCard admin={can("admin")} />}>
                    {(c) => <ConnectionCard connection={c()} admin={can("admin")} />}
                  </Show>
                )}
              </Show>
            }
          >
            {(list) => <ChooseCard repositories={list()} onConnected={connected} />}
          </Show>
        </Show>
      </div>
    </Show>
  );
}

function ConnectCard(props: { admin: boolean }) {
  const start = useStart();
  return (
    <Card labelledBy="github-connect" title={t("themeGithub.connectTitle")}>
      <div class="flex flex-col gap-5">
        <ul class="flex flex-col gap-3 text-sm">
          <For each={["how1", "how2", "how3"] as const}>
            {(key) => (
              <li class="flex gap-3">
                <Icon name="check-circle" class="mt-0.5 shrink-0 text-success-600" />
                <span class="max-w-prose">{t(`themeGithub.${key}`)}</span>
              </li>
            )}
          </For>
        </ul>
        <Show when={props.admin} fallback={<p class="text-sm">{t("themeGithub.askAdmin")}</p>}>
          <p class="max-w-prose text-sm text-muted-foreground">{t("themeGithub.connectNote")}</p>
          <Show when={start.isError}>
            <Alert tone="error">
              <ErrorText error={start.error} />
            </Alert>
          </Show>
          <div>
            <Button
              variant="confirm"
              loading={start.isPending || start.isSuccess}
              onClick={() => start.mutate(false)}
            >
              {t("themeGithub.connect")}
            </Button>
          </div>
        </Show>
      </div>
    </Card>
  );
}

function ChooseCard(props: {
  repositories: readonly Repository[];
  onConnected: (view: Schemas["ThemeGithubState"]) => void;
}) {
  const [chosen, setChosen] = createSignal(props.repositories[0]);
  const [branch, setBranch] = createSignal(chosen()?.default_branch ?? "");
  const start = useStart();
  const connect = createMutation(() => ({
    mutationFn: (repository_id: number) =>
      unwrap(
        api.PUT("/admin/v1/themes/github", {
          ...header(),
          body: { repository_id, branch: branch() },
        }),
      ),
    onSuccess: props.onConnected,
  }));
  return (
    <Card
      labelledBy="github-choose"
      title={t("themeGithub.chooseTitle")}
      description={props.repositories.length ? t("themeGithub.chooseHint") : undefined}
    >
      <div class="flex flex-col gap-6">
        <Show when={chosen()} fallback={<p class="text-sm">{t("themeGithub.none")}</p>}>
          {(repository) => (
            <form
              class="flex flex-col gap-5"
              onSubmit={(e) => {
                e.preventDefault();
                connect.mutate(repository().id);
              }}
            >
              <SelectField
                label={t("themeGithub.repository")}
                value={String(repository().id)}
                options={props.repositories.map((r) => ({ value: String(r.id), label: r.name }))}
                onChange={(id) => {
                  const next = props.repositories.find((r) => String(r.id) === id);
                  setChosen(next);
                  setBranch(next?.default_branch ?? "");
                }}
              />
              <TextField
                label={t("themeGithub.branch")}
                description={t("themeGithub.branchHelp", { name: repository().default_branch })}
                required
                autocomplete="off"
                maxLength={200}
                value={branch()}
                onChange={setBranch}
              />
              <p class="max-w-prose text-sm text-muted-foreground">{t("themeGithub.chooseNote")}</p>
              <Show when={connect.isError}>
                <Alert tone="error">
                  <ErrorText error={connect.error} />
                </Alert>
              </Show>
              <div>
                <Button type="submit" variant="confirm" loading={connect.isPending}>
                  {t("themeGithub.choose")}
                </Button>
              </div>
            </form>
          )}
        </Show>
        <div class="flex flex-col items-start gap-2 border-t border-border pt-4 text-sm">
          <Show when={props.repositories.length}>
            <p class="font-semibold text-heading">{t("themeGithub.missing")}</p>
          </Show>
          <p class="max-w-prose text-muted-foreground">{t("themeGithub.missingHint")}</p>
          <Show when={start.isError}>
            <Alert tone="error">
              <ErrorText error={start.error} />
            </Alert>
          </Show>
          <Button loading={start.isPending || start.isSuccess} onClick={() => start.mutate(true)}>
            {t("themeGithub.allow")}
          </Button>
        </div>
      </div>
    </Card>
  );
}

function ConnectionCard(props: { connection: Connection; admin: boolean }) {
  const qc = useQueryClient();
  const c = () => props.connection;
  const status = () => stateOf(c());
  const [asking, setAsking] = createSignal(false);
  const sync = createMutation(() => ({
    mutationFn: () => unwrap(api.POST("/admin/v1/themes/github/sync", header())),
    onSuccess: (view) => qc.setQueryData(tenantKey("theme-github"), view),
  }));
  const disconnect = createMutation(() => ({
    mutationFn: async () => {
      const res = await api.DELETE("/admin/v1/themes/github", header());
      if (res.error) await unwrap(Promise.resolve(res));
    },
    onSuccess: async () => {
      await qc.invalidateQueries({ queryKey: tenantKey("theme-github") });
      showToast({ title: t("themeGithub.disconnected"), closeLabel: t("common.close") });
      setTimeout(() => showSection("github-connect"));
    },
    onSettled: () => setAsking(false),
  }));
  const failure = () => sync.error ?? disconnect.error;
  return (
    <Card
      labelledBy="github-connection"
      title={
        <a
          href={c().repository_url}
          target="_blank"
          rel="noopener noreferrer"
          class="inline-flex items-center gap-1.5 wrap-anywhere hover:text-accent-700 hover:underline"
        >
          {c().repository}
          <Icon name="external-link" />
          <span class="sr-only"> ({t("themeGithub.newWindow")})</span>
        </a>
      }
      actions={<Badge tone={STATE_TONES[status()]}>{t(`themeGithub.${status()}`)}</Badge>}
      footer={
        <Show when={props.admin}>
          <Button loading={sync.isPending || c().syncing} onClick={() => sync.mutate()}>
            {t("themeGithub.sync")}
          </Button>
          <Button category="tertiary" onClick={() => setAsking(true)}>
            {t("themeGithub.disconnect")}
          </Button>
        </Show>
      }
    >
      <div class="flex flex-col gap-4">
        <Show when={failure()}>
          {(error) => (
            <Alert tone="error">
              <ErrorText error={error()} />
            </Alert>
          )}
        </Show>
        <Show when={!c().syncing && c().problem}>
          {(problem) => (
            <Alert tone={status() === "broken" ? "error" : "info"}>
              {t(`themeGithub.problem.${problem()}`, { branch: c().branch })}
              <Show when={c().problem_details.length}>
                <ul class="mt-2 list-disc pl-5">
                  <For each={c().problem_details}>
                    {(line) => <li class="font-mono text-xs wrap-anywhere">{line}</li>}
                  </For>
                </ul>
              </Show>
            </Alert>
          )}
        </Show>
        <Show when={c().proposed}>
          {(proposed) => (
            <Alert
              tone="info"
              title={t("themeGithub.proposedTitle", { number: proposed().number })}
            >
              <p>{t("themeGithub.proposedText")}</p>
              <a
                href={proposed().pull_request}
                target="_blank"
                rel="noopener noreferrer"
                class={linkClass}
              >
                {t("themeGithub.openProposal")}
                <span class="sr-only"> ({t("themeGithub.newWindow")})</span>
              </a>
            </Alert>
          )}
        </Show>
        <dl class="grid gap-x-4 gap-y-3 text-sm @2xl:grid-cols-2 [&_dt]:text-muted-foreground">
          <div>
            <dt>{t("themeGithub.branch")}</dt>
            <dd class="font-mono wrap-anywhere">{c().branch}</dd>
          </div>
          <div>
            <dt>{t("themeGithub.lastRead")}</dt>
            <dd>
              {c().checked_at ? formatDateTime(c().checked_at as string) : t("themeGithub.never")}
            </dd>
          </div>
          <Switch
            fallback={
              <div>
                <dt>{t("themeGithub.version")}</dt>
                <dd>{t("themeGithub.noVersion")}</dd>
              </div>
            }
          >
            <Match when={c().version}>
              {(version) => (
                <>
                  <div>
                    <dt>{t("themeGithub.lastCommit")}</dt>
                    <dd>
                      <CommitLine commit={c().commit} />
                    </dd>
                  </div>
                  <div>
                    <dt>{t("themeGithub.version")}</dt>
                    <dd class="flex flex-wrap items-center gap-2">
                      <A href={`/themes?version=${version().id}`} class={linkClass}>
                        {t("themes.version", { number: version().number })}
                      </A>
                      <Badge tone={statusTone(version().status)}>
                        {t(`themes.statuses.${version().status as "ready"}`)}
                      </Badge>
                    </dd>
                  </div>
                </>
              )}
            </Match>
          </Switch>
        </dl>
        <Show when={c().left_out}>
          <p class="text-sm text-muted-foreground">{plural("themeGithub.leftOut", c().left_out)}</p>
        </Show>
      </div>
      <ConfirmDialog
        open={asking()}
        onOpenChange={setAsking}
        title={t("themeGithub.disconnectTitle")}
        description={t("themeGithub.disconnectHint")}
        confirmLabel={t("themeGithub.disconnect")}
        cancelLabel={t("common.cancel")}
        danger
        pending={disconnect.isPending}
        onConfirm={() => disconnect.mutate()}
      />
    </Card>
  );
}
