import { Alert, Button, Dialog, showToast } from "@platform/ui";
import { createEffect, createSignal, onCleanup, Show } from "solid-js";
import { formatDateTime, t } from "../../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../../lib/api.ts";
import { noAnswer } from "../../lib/order-items.ts";
import { pieces } from "../../lib/orders.ts";
import { ChangedItems } from "./ChangedItems.tsx";
import { refusalText } from "./ItemsDialog.tsx";
import { useFulfillmentRefresh, viewMoney } from "./shared.tsx";

export function WaitingChange(props: { data: Schemas["AdminOrder"] }) {
  const refresh = useFulfillmentRefresh();
  const change = () => props.data.order.payment.change ?? undefined;
  const [asked, setAsked] = createSignal<string>();
  const [dropping, setDropping] = createSignal(false);
  const [problem, setProblem] = createSignal("");
  const [ended, setEnded] = createSignal(false);
  let opener: HTMLButtonElement | undefined;
  let alive = true;
  onCleanup(() => {
    alive = false;
  });

  const keep = () => {
    if (dropping()) return;
    setAsked(undefined);
    setTimeout(() => opener?.focus());
  };

  const close = (endedWithoutUs: boolean) => {
    setAsked(undefined);
    setEnded(endedWithoutUs);
    setTimeout(() => document.getElementById("main")?.focus());
  };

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
    if (failure && change()?.id === edit)
      setProblem(
        noAnswer(failure)
          ? t("orderItems.waiting.stillWaits")
          : refusalText(failure, props.data.order.shipping.carrier),
      );
    else close(Boolean(failure));
    setDropping(false);
    if (!failure)
      showToast({ title: t("orderItems.waiting.dropped"), closeLabel: t("common.close") });
  };
  createEffect(() => {
    if (asked() && asked() !== change()?.id && !dropping()) close(true);
  });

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
                  ref={opener}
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
              <ChangedItems added={pieces(now().added)} removed={pieces(now().removed)} />
              <Show when={!props.data.order.payment.checking_until}>
                <p class="mt-1">
                  {t("orderItems.waiting.asked", {
                    amount: viewMoney(now().difference),
                    date: formatDateTime(now().expires_at),
                  })}
                </p>
              </Show>
              <p class="mt-1">{t("orderItems.waiting.blocked")}</p>
            </Alert>
            <Dialog
              open={asked() === now().id}
              onOpenChange={(open) => !open && keep()}
              title={t("orderItems.waiting.drop")}
              description={t("orderItems.waiting.dropAsk")}
              size="sm"
              footer={
                <>
                  <Button aria-disabled={dropping()} onClick={keep}>
                    {t("orderItems.waiting.keep")}
                  </Button>
                  <Button
                    variant="danger"
                    aria-busy={dropping()}
                    aria-disabled={dropping()}
                    onClick={() => void drop(now().id)}
                  >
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
