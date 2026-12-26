import { t } from "@platform/storefront-sdk/format";
import type { CheckoutView } from "@platform/storefront-sdk/types";
import { createSignal, onMount, Show } from "solid-js";
import { couponProblem } from "../lib/coupon";
import { Button, TextField } from "../ui.tsx";

const STORAGE = "checkout:coupon";

export const keepTypedCode = (code: string) => {
  try {
    if (code) sessionStorage.setItem(STORAGE, code);
    else sessionStorage.removeItem(STORAGE);
  } catch {
    return;
  }
};

const typedCode = () => {
  try {
    return sessionStorage.getItem(STORAGE) ?? "";
  } catch {
    return "";
  }
};

export default function DiscountCode(props: {
  m: Record<string, string>;
  coupon: CheckoutView["cart"]["coupon"];
  typed: string;
  problem: string;
  busy: boolean;
  onType: (code: string) => void;
  onChange: (code: string | null) => Promise<boolean>;
}) {
  const m = props.m;
  const [open, setOpen] = createSignal(Boolean(props.coupon));
  let field: HTMLInputElement | undefined;
  let removeButton: HTMLButtonElement | undefined;
  onMount(() => {
    const code = props.coupon ? "" : typedCode();
    if (!code) return;
    props.onType(code);
    setOpen(true);
  });
  const reason = () => couponProblem(props.coupon?.reason ?? null);

  async function apply() {
    if (props.busy) return;
    const code = props.typed.trim();
    const applied = code !== "" && (await props.onChange(code));
    (applied ? removeButton : field)?.focus();
  }

  async function remove() {
    if (await props.onChange(null)) field?.focus();
  }

  return (
    <details
      class="mt-3 border-t border-border pt-1 text-sm"
      open={open()}
      onToggle={(e) => setOpen(e.currentTarget.open)}
    >
      <summary class="flex min-h-control w-fit cursor-pointer items-center text-identity-ink underline">
        {t(m, "checkout.coupon_have")}
      </summary>
      <Show
        when={props.coupon}
        fallback={
          <div class="flex items-start gap-2 pb-1">
            <TextField
              class="min-w-0 flex-1"
              ref={(el) => {
                field = el;
              }}
              label={t(m, "cart.coupon")}
              autocomplete="off"
              maxLength={64}
              value={props.typed}
              onChange={props.onType}
              onEnter={() => void apply()}
              error={props.problem}
            />
            <Button class="mt-5" loading={props.busy} onClick={() => void apply()}>
              {t(m, "cart.coupon_apply")}
            </Button>
          </div>
        }
      >
        {(coupon) => (
          <>
            <div class="flex items-center justify-between gap-2">
              <span class="min-w-0 font-semibold [overflow-wrap:anywhere]">{coupon().code}</span>
              <Button
                ref={(el: HTMLButtonElement) => {
                  removeButton = el;
                }}
                variant="ghost"
                aria-label={t(m, "checkout.coupon_remove", { code: coupon().code })}
                disabled={props.busy}
                onClick={() => void remove()}
              >
                {t(m, "cart.remove")}
              </Button>
            </div>
            <Show when={reason()}>{(why) => <p class="text-sale">{t(m, why())}</p>}</Show>
          </>
        )}
      </Show>
    </details>
  );
}
