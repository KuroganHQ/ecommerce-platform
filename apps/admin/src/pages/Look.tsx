import { Alert, Badge, Button, Card, Collapse, linkClass, showToast } from "@platform/ui";
import { A, useNavigate } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { type Accessor, createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import { ActionButton } from "../components/ActionButton.tsx";
import { Jumps } from "../components/Jumps.tsx";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { SaveBar } from "../components/SaveBar.tsx";
import { LookFields, Swatches, valueName } from "../components/theme/LookFields.tsx";
import { PreviewFrame, previewLinkQuery } from "../components/theme/Preview.tsx";
import { formatDateTime, t } from "../i18n/index.ts";
import {
  ApiError,
  api,
  type Schemas,
  submission,
  tenantHeader,
  tenantId,
  unwrap,
} from "../lib/api.ts";
import { refusal } from "../lib/content-api.ts";
import {
  after,
  type Changes,
  changedKeys,
  type HardToRead,
  hardToRead,
  inScreenColours,
  realChanges,
  refusedPairs,
  trimmed,
  withChanges,
} from "../lib/look.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { useLook } from "../lib/queries.ts";
import { COLOR_SECTIONS, type TokenGroups, tokenErrors, tokenGroups } from "../lib/themes.ts";

type Editor = Schemas["LookEditor"];
type Version = Schemas["LookVersion"];
type Edits = { changes: Changes; start: Editor };

const sameLook = (a: Editor, b: Editor) =>
  a.revision_id === b.revision_id && (a.version ?? null) === (b.version ?? null);
const draft = (changes: Changes, start: Editor): Edits | undefined => {
  const real = realChanges(changes, tokenGroups(start.tokens));
  return Object.keys(real).length > 0 ? { changes: real, start } : undefined;
};
const shownRatio = (ratio: number) => String(Math.floor(ratio * 100) / 100);

export default function Look() {
  const qc = useQueryClient();
  const navigate = useNavigate();
  const { can } = useMembership();
  const look = useLook();
  const versions = createQuery(() => ({
    queryKey: tenantKey("look-versions"),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/themes/look/versions", { params: { header: tenantHeader() } })),
  }));
  const link = createQuery(() => previewLinkQuery(look.data?.revision_id));
  const usage = createQuery(() => ({
    queryKey: tenantKey("look-usage", look.data?.revision_id),
    enabled: Boolean(look.data),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/themes/look/usage", { params: { header: tenantHeader() } })),
    staleTime: Number.POSITIVE_INFINITY,
  }));
  const unused = () => usage.data?.usage?.unused ?? [];
  const [edits, setEdits] = createSignal<Edits>();
  const [error, setError] = createSignal<string>();
  const [refused, setRefused] = createSignal<ApiError>();

  const goLive = async (
    sent: Changes,
    message: string,
    send: (header: ReturnType<typeof tenantHeader>) => Promise<unknown>,
  ) => {
    setError(undefined);
    const header = tenantHeader();
    const editorKey = tenantKey("look");
    const stale = [editorKey, tenantKey("look-versions"), tenantKey("theme-revision")];
    await send(header);
    await Promise.all(stale.map((queryKey) => qc.invalidateQueries({ queryKey })));
    if (tenantId() !== header["X-Tenant-Id"]) return;
    const now = qc.getQueryData<Editor>(editorKey);
    setEdits((typed) => now && draft(after(typed?.changes ?? {}, sent), now));
    showToast({ title: message, closeLabel: t("common.close") });
  };
  const failed = (e: unknown) => {
    const values = ["unreadable_look", "invalid_look"];
    if (e instanceof ApiError && values.includes(e.code)) setRefused(e);
    setError(refusal(e));
    setEdits((typed) => typed && draft(typed.changes, typed.start));
    void qc.invalidateQueries({ queryKey: tenantKey("look") });
  };
  const publish = createMutation(() => ({
    mutationFn: ({
      changes,
      start: { revision_id, version },
      tokens,
    }: Edits & { tokens: TokenGroups }) =>
      goLive(changes, t("look.published"), (header) =>
        unwrap(
          api.POST("/admin/v1/themes/look", {
            params: { header },
            body: { revision_id, version, tokens },
          }),
        ),
      ),
    onError: failed,
  }));
  const restore = createMutation(() => ({
    mutationFn: (id: string) =>
      goLive({}, t("look.restored"), (header) =>
        unwrap(
          api.POST("/admin/v1/themes/look/versions/{id}/restore", {
            params: { header, path: { id } },
          }),
        ),
      ),
    onError: failed,
  }));
  const creation = submission();
  let open = true;
  onCleanup(() => {
    open = false;
  });
  const test = createMutation(() => ({
    mutationFn: async ({
      start: { revision_id, version },
      tokens,
    }: Edits & { tokens: TokenGroups }) => {
      setError(undefined);
      const shop = tenantId();
      const list = tenantKey("experiments");
      const body: Schemas["NewExperiment"] = {
        name: "look",
        change: { kind: "look", look: { revision_id, version, tokens } },
      };
      const made = await unwrap(
        api.POST("/admin/v1/experiments", { params: { header: creation.header(body) }, body }),
      );
      creation.done();
      await qc.invalidateQueries({ queryKey: list });
      if (!open || tenantId() !== shop) return;
      navigate(`/experiments/${made.id}`);
      showToast({ title: t("experiments.form.created"), closeLabel: t("common.close") });
    },
    onError: failed,
  }));
  const busy = () => publish.isPending || restore.isPending || test.isPending;

  const page = (data: Accessor<Editor>) => {
    const saved = createMemo(() => tokenGroups(data().tokens));
    const changes = () => edits()?.changes ?? {};
    const typed = createMemo(() => withChanges(saved(), changes()));
    const shown = createMemo(() => withChanges(saved(), trimmed(changes())));
    const changed = createMemo(() => changedKeys(saved(), shown()));
    const pairs = createMemo(() => {
      const found = hardToRead(shown(), saved(), data().contrast);
      const others = refusedPairs(refused()?.detail ?? "").filter(
        (r) => !found.some((p) => p.text === r.text && p.on === r.on),
      );
      return [...found, ...others];
    });
    const pairText = (p: HardToRead) =>
      t("look.pair", {
        text: valueName(`colors.${p.text}`),
        on: valueName(`colors.${p.on}`),
        ratio: shownRatio(p.ratio),
        min: String(p.min),
      });
    const problems = createMemo(() => {
      const found: Record<string, string> = {};
      for (const p of pairs()) for (const key of p.marked) found[key] ??= pairText(p);
      for (const [k, v] of Object.entries(shown().colors))
        if (v !== saved().colors[k] && !inScreenColours(v))
          found[`colors.${k}`] = t("look.offScreen");
      const [value] = /^(colors|fonts|radius)\.[a-z0-9-]+/.exec(refused()?.detail ?? "") ?? [];
      if (value) found[value] = t("errors.invalid_look");
      for (const [key, kind] of Object.entries(tokenErrors(shown())))
        found[key] = t(`themes.invalid.${kind}`);
      return found;
    });
    const overtaken = () => {
      const start = edits()?.start;
      return !!start && !busy() && !sameLook(start, data());
    };
    const locked = () => !can("admin") || !!data().theme_test;
    const ready = () =>
      changed().length > 0 &&
      !locked() &&
      !overtaken() &&
      !busy() &&
      Object.keys(problems()).length === 0;
    const fonts = createMemo(() => [
      ...new Set([...Object.values(saved().fonts), ...data().fonts]),
    ]);
    const change = (value: string, to: string) => {
      if (locked() || test.isPending) return;
      setRefused(undefined);
      const start = edits()?.start ?? data();
      const now = { ...changes(), [value]: to };
      setEdits(busy() ? { changes: now, start } : draft(now, start));
    };
    return (
      <>
        <form
          class="flex min-w-0 flex-col gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            const now = edits();
            if (now && ready()) publish.mutate({ ...now, tokens: shown() });
          }}
        >
          <Show when={data().theme_test}>
            {(test) => (
              <Alert
                tone="warning"
                live
                title={t(test().look_test ? "look.lockedByLookTitle" : "look.lockedTitle")}
              >
                {t("look.locked", { name: test().name })}{" "}
                <Show when={can("admin")}>
                  <A href={`/experiments/${test().id}`} class={linkClass}>
                    {t("homePage.openTest")}
                  </A>
                </Show>
              </Alert>
            )}
          </Show>
          <Show when={overtaken()}>
            <Alert
              tone="warning"
              live
              title={t("look.overtakenTitle")}
              actions={
                <Button
                  onClick={() => {
                    setError(undefined);
                    setEdits(draft(changes(), data()));
                    document.getElementById("look-publish")?.querySelector("button")?.focus();
                  }}
                >
                  {t("look.overtakenAction")}
                </Button>
              }
            >
              {t("look.overtaken")}
            </Alert>
          </Show>
          <Card labelledBy="look-values" title={t("look.values")}>
            <div class="mb-5 flex flex-col gap-2 text-sm text-muted-foreground empty:hidden">
              <Show when={unused().length > 0}>
                <p>{t("look.unused", { values: unused().map(valueName).join(", ") })}</p>
              </Show>
              <Show when={usage.data?.usage?.fixed_buy_label}>
                <p>{t("look.fixedBuyLabel")}</p>
              </Show>
              <Show when={usage.isError || (usage.data && !usage.data.usage)}>
                <p>{t("look.usageUnknown")}</p>
              </Show>
            </div>
            <LookFields
              shown={typed()}
              fonts={fonts()}
              problems={problems()}
              unused={unused()}
              locked={locked() || test.isPending}
              onChange={change}
            />
          </Card>
          <div role="status" class="empty:hidden">
            <Show when={pairs().length > 0}>
              <Alert tone="warning" title={t("look.hardToRead")}>
                <ul class="list-disc pl-4">
                  <For each={pairs().map(pairText)}>{(text) => <li>{text}</li>}</For>
                </ul>
              </Alert>
            </Show>
          </div>
          <Show when={!overtaken() && error()}>
            {(message) => <Alert tone="error">{message()}</Alert>}
          </Show>
          <Show when={can("admin")}>
            <div id="look-publish" class="contents">
              <SaveBar>
                <ActionButton submit pending={publish.isPending} off={!ready()}>
                  {t("homePage.publish")}
                </ActionButton>
                <ActionButton
                  pending={test.isPending}
                  off={!ready()}
                  onClick={() => {
                    const now = edits();
                    if (now) test.mutate({ ...now, tokens: shown() });
                  }}
                >
                  {t("look.test")}
                </ActionButton>
                <Show when={changed().length > 0 && !busy()}>
                  <Button
                    category="tertiary"
                    onClick={() => {
                      setEdits(undefined);
                      setRefused(undefined);
                      setError(undefined);
                      document.getElementById("look-publish")?.querySelector("button")?.focus();
                    }}
                  >
                    {t("themes.discardTokens")}
                  </Button>
                </Show>
              </SaveBar>
            </div>
          </Show>
        </form>
        <Card
          labelledBy="look-preview"
          title={t("homePage.preview")}
          class="@4xl:sticky @4xl:top-4 @4xl:row-span-2"
        >
          <p role="status" data-testid="preview-state" class="mb-3 text-sm text-muted-foreground">
            {t(changed().length > 0 ? "look.previewDraft" : "look.previewLive")}
          </p>
          <Show when={link.error}>{(e) => <Alert tone="info">{refusal(e())}</Alert>}</Show>
          <Show when={link.data}>
            {(l) => <PreviewFrame title={t("homePage.preview")} url={l().url} tokens={shown()} />}
          </Show>
        </Card>
      </>
    );
  };

  const history = (items: Accessor<Version[]>) => {
    const ids = createMemo(() => items().map((v) => v.id), [], {
      equals: (a, b) => a.join() === b.join(),
    });
    return (
      <ul class="divide-y divide-border">
        <For each={ids()}>
          {(id) => (
            <Show when={items().find((v) => v.id === id)}>
              {(v) => (
                <li class="flex flex-wrap items-center justify-between gap-3 py-3">
                  <div class="flex min-w-0 flex-col gap-1 text-sm">
                    <p class="flex flex-wrap items-center gap-2 font-semibold text-heading">
                      {t("look.version", { number: v().number })}
                      <Swatches
                        colors={COLOR_SECTIONS.main.flatMap(
                          (k) => tokenGroups(v().tokens).colors[k] ?? [],
                        )}
                      />
                      <Show when={v().live}>
                        <Badge tone="success">{t("homePage.live")}</Badge>
                      </Show>
                    </p>
                    <p class="figures text-muted-foreground wrap-anywhere">
                      {formatDateTime(v().published_at)}
                      <Show when={v().author_email}>{(email) => <> · {email()}</>}</Show>
                    </p>
                  </div>
                  <Show when={can("admin") && !v().live}>
                    <ActionButton
                      small
                      label={t("look.restoreVersion", { number: v().number })}
                      pending={restore.isPending && restore.variables === id}
                      off={busy() || !!look.data?.theme_test}
                      onClick={() => restore.mutate(id)}
                    >
                      {t("homePage.restore")}
                    </ActionButton>
                  </Show>
                </li>
              )}
            </Show>
          )}
        </For>
      </ul>
    );
  };

  return (
    <>
      <PageHeader title={t("themes.tokens")} description={t("look.lead")} />
      <Show when={!can("admin")}>
        <Alert tone="info" class="mb-4 max-w-2xl">
          {t("emails.adminOnly")}
        </Alert>
      </Show>
      <Show when={look.data}>
        <Jumps
          label={t("themes.parts")}
          to={[
            { headingId: "look-values", label: t("look.values") },
            { headingId: "look-preview", label: t("homePage.preview") },
          ]}
        />
      </Show>
      <div class="grid items-start gap-4 @4xl:grid-cols-2">
        <Show when={look.data} fallback={<QueryState query={look}>{() => null}</QueryState>}>
          {page}
        </Show>
        <section
          aria-label={t("homePage.history")}
          class="min-w-0 rounded-lg border border-border px-4 py-2"
        >
          <Collapse summary={t("homePage.history")}>
            <QueryState query={versions}>{() => null}</QueryState>
            <Show when={versions.data?.items}>
              {(items) => (
                <Show
                  when={items().length}
                  fallback={<p class="text-sm">{t("homePage.noHistory")}</p>}
                >
                  {history(items)}
                </Show>
              )}
            </Show>
          </Collapse>
        </section>
      </div>
    </>
  );
}
