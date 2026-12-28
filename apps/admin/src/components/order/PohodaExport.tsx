import { Alert, Button, Dialog } from "@platform/ui";
import { createMutation } from "@tanstack/solid-query";
import { createSignal, createUniqueId, Show } from "solid-js";
import { errorMessage, t } from "../../i18n/index.ts";
import { lastMonth } from "../../lib/analytics.ts";
import { api, tenantHeader, unwrap } from "../../lib/api.ts";
import { download } from "../../lib/portability.ts";
import { DateInput } from "../DateInput.tsx";

export function PohodaExport() {
  const [open, setOpen] = createSignal(false);
  const [period, setPeriod] = createSignal(lastMonth());
  const formId = createUniqueId();
  const save = createMutation(() => ({
    mutationFn: (body: ReturnType<typeof period>) =>
      unwrap(
        api.POST("/admin/v1/invoices/pohoda", {
          params: { header: tenantHeader() },
          body,
          parseAs: "text",
        }),
      ),
    onSuccess: (xml, { from, to }) => {
      download(xml, "application/xml", `pohoda-${from}-${to}.xml`);
      setOpen(false);
    },
  }));
  return (
    <>
      <Button
        icon="export"
        onClick={() => {
          save.reset();
          setPeriod(lastMonth());
          setOpen(true);
        }}
      >
        {t("pohoda.title")}
      </Button>
      <Dialog
        open={open()}
        onOpenChange={(shown) => !shown && !save.isPending && setOpen(false)}
        size="sm"
        title={t("pohoda.title")}
        description={t("pohoda.intro")}
        footer={
          <>
            <Button disabled={save.isPending} onClick={() => setOpen(false)}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" form={formId} variant="confirm" loading={save.isPending}>
              {t("pohoda.download")}
            </Button>
          </>
        }
      >
        <form
          id={formId}
          class="grid gap-4"
          onSubmit={(event) => {
            event.preventDefault();
            if (!save.isPending) save.mutate(period());
          }}
        >
          <div class="flex flex-wrap gap-4">
            <DateInput
              label={t("pohoda.from")}
              value={period().from}
              max={period().to}
              required
              onChange={(from) => setPeriod({ ...period(), from })}
            />
            <DateInput
              label={t("pohoda.to")}
              value={period().to}
              min={period().from}
              required
              onChange={(to) => setPeriod({ ...period(), to })}
            />
          </div>
          <p class="text-sm text-muted-foreground">{t("pohoda.again")}</p>
          <p class="text-sm text-muted-foreground">{t("pohoda.settings")}</p>
          <p class="text-sm text-muted-foreground">{t("pohoda.currency")}</p>
          <Show when={save.error}>
            {(error) => <Alert tone="error">{errorMessage(error())}</Alert>}
          </Show>
        </form>
      </Dialog>
    </>
  );
}
