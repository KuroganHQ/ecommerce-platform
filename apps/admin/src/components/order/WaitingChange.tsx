import { Alert, Button, Dialog, showToast } from "@platform/ui";
import { createSignal, For, onCleanup, Show } from "solid-js";
import { formatDateTime, t } from "../../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../../lib/api.ts";
import { noAnswer } from "../../lib/order-items.ts";
import { nameOf, refusalText } from "./ItemsDialog.tsx";
import { useFulfillmentRefresh, viewMoney } from "./shared.tsx";

export function WaitingChange(props: { data: Schemas["AdminOrder"] }) {
  const refresh = useFulfillmentRefresh();
  const change = () => props.data.order.payment.change ?? undefined;
  const [asked, setAsked] = createSignal<string>();
  const [dropping, setDropping] = createSignal(false);
  const [problem, setProblem] = createSignal("");
  const [ended, setEnded] = createSignal(false);
  let alive = true;
  onCleanup(() => {
    alive = false;
  });

  const drop = async (edit: string) => {
    if (dropping()) return;
    setDropping(true);
    setProblem("");
    let failure: unknown;
    try {
      await unwrap(
        api.DELETE("/admin/v1/orders/{id}/edits/{edit}", {
          params: { header: tenantHeader(), path: { id: props.data.order.id, edit } },
        }),
      );
    } catch (error) {
      failure = error;
    }
    await refresh();
    if (!alive) return;
    setDropping(false);
    if (failure && change()?.id === edit) {
      setProblem(noAnswer(failure) ? t("orderItems.waiting.stillWaits") : refusalText(failure));
      return;
    }
    setAsked(undefined);
    if (failure) setEnded(true);
    else showToast({ title: t("orderItems.waiting.dropped"), closeLabel: t("common.close") });
    setTimeout(() => document.getElementById("main")?.focus());
  };

  return (
    <>
      <Show when={ended()}>
        <Alert tone="info" live dismissLabel={t("common.close")} onDismiss={() => setEnded(false)}>
          {t("orderItems.waiting.ended")}
        </Alert>
      </Show>
      <Show when={change()}>
        {(now) => (
          <section aria-label={t("orderItems.waiting.title")}>
            <Alert
              tone="warning"
              title={t("orderItems.waiting.title")}
              actions={
                <Button
                  onClick={() => {
                    setProblem("");
                    setEnded(false);
                    setAsked(now().id);
                  }}
                >
                  {t("orderItems.waiting.drop")}
                </Button>
              }
            >
              <ul>
                <For each={now().removed}>
                  {(item) => <li>{`− ${item.quantity} × ${nameOf(item)}`}</li>}
                </For>
                <For each={now().added}>
                  {(item) => <li>{`+ ${item.quantity} × ${nameOf(item)}`}</li>}
                </For>
              </ul>
              <p class="mt-1">
                {t("orderItems.waiting.asked", {
                  amount: viewMoney(now().difference),
                  date: formatDateTime(now().expires_at),
                })}
              </p>
              <p class="mt-1">{t("orderItems.waiting.blocked")}</p>
            </Alert>
            <Dialog
              open={asked() === now().id}
              onOpenChange={(open) => !open && !dropping() && setAsked(undefined)}
              title={t("orderItems.waiting.drop")}
              description={t("orderItems.waiting.dropAsk")}
              size="sm"
              footer={
                <>
                  <Button disabled={dropping()} onClick={() => setAsked(undefined)}>
                    {t("orderItems.waiting.keep")}
                  </Button>
                  <Button variant="danger" loading={dropping()} onClick={() => void drop(now().id)}>
                    {t("orderItems.waiting.drop")}
                  </Button>
                </>
              }
            >
              <Show when={problem()}>
                <Alert tone="error">{problem()}</Alert>
              </Show>
            </Dialog>
          </section>
        )}
      </Show>
    </>
  );
}
