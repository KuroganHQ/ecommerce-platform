import { t } from "@platform/storefront-sdk/format";
import type { SignInResult } from "@platform/storefront-sdk/types";
import { createSignal, onMount, Show } from "solid-js";
import { call } from "../lib/client";
import { Button, TextField } from "../ui.tsx";
import HydratedControls from "./HydratedControls";

type M = Record<string, string>;

const EMAIL = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;

export function problemText(m: M, code: string | null): string {
  switch (code) {
    case "invalid_credentials":
      return t(m, "account.invalid_credentials");
    case "too_many_attempts":
      return t(m, "account.too_many");
    case "invalid_email":
      return t(m, "account.invalid_email");
    default:
      return t(m, "account.error");
  }
}

export type GoogleNote = "confirm" | "failed" | "too_many";
const NOTES: Record<GoogleNote, string> = {
  confirm: "account.google_confirm",
  failed: "account.google_failed",
  too_many: "account.too_many",
};
export const googleNote = (value: string | null): GoogleNote | undefined =>
  value !== null && Object.hasOwn(NOTES, value) ? (value as GoogleNote) : undefined;

const GoogleLogo = () => (
  <svg viewBox="0 0 48 48" width="18" height="18" aria-hidden="true">
    <path
      fill="#EA4335"
      d="M24 9.5c3.54 0 6.71 1.22 9.21 3.6l6.85-6.85C35.9 2.38 30.47 0 24 0 14.62 0 6.51 5.38 2.56 13.22l7.98 6.19C12.43 13.72 17.74 9.5 24 9.5z"
    />
    <path
      fill="#4285F4"
      d="M46.98 24.55c0-1.57-.15-3.09-.38-4.55H24v9.02h12.94c-.58 2.96-2.26 5.48-4.78 7.18l7.73 6c4.51-4.18 7.09-10.36 7.09-17.65z"
    />
    <path
      fill="#FBBC05"
      d="M10.53 28.59c-.48-1.45-.76-2.99-.76-4.59s.27-3.14.76-4.59l-7.98-6.19C.92 16.46 0 20.12 0 24c0 3.88.92 7.54 2.56 10.78l7.97-6.19z"
    />
    <path
      fill="#34A853"
      d="M24 48c6.48 0 11.93-2.13 15.89-5.81l-7.73-6c-2.15 1.45-4.92 2.3-8.16 2.3-6.26 0-11.57-4.22-13.47-9.91l-7.98 6.19C6.51 42.62 14.62 48 24 48z"
    />
  </svg>
);

/** Sign in with an email link (default), with Google or with a password (A5). */
export default function SignIn(props: {
  m: M;
  redirect?: string | undefined;
  google?: boolean;
  note?: GoogleNote | undefined;
}) {
  const m = props.m;
  const [email, setEmail] = createSignal("");
  const [password, setPassword] = createSignal("");
  const [busy, setBusy] = createSignal<"link" | "password" | "google" | null>(null);
  const [error, setError] = createSignal("");
  const [sent, setSent] = createSignal("");

  const validEmail = () => EMAIL.test(email().trim());

  async function sendLink(e: SubmitEvent) {
    e.preventDefault();
    setError("");
    setSent("");
    if (!validEmail()) return setError(t(m, "account.invalid_email"));
    setBusy("link");
    const r = await call("POST", "/_p/account/magic-link", {
      email: email().trim(),
      ...(props.redirect ? { redirect: props.redirect } : {}),
    });
    setBusy(null);
    if (r.ok) setSent(t(m, "account.link_sent", { email: email().trim() }));
    else setError(problemText(m, r.code));
  }

  async function signIn(e: SubmitEvent) {
    e.preventDefault();
    setError("");
    setSent("");
    if (!validEmail()) return setError(t(m, "account.invalid_email"));
    setBusy("password");
    const r = await call<SignInResult>("POST", "/_p/account/login", {
      email: email().trim(),
      password: password(),
      ...(props.redirect ? { redirect: props.redirect } : {}),
    });
    setBusy(null);
    if (r.ok && r.data) window.location.assign(r.data.redirect);
    else setError(problemText(m, r.code));
  }

  async function toGoogle() {
    setError("");
    setSent("");
    setBusy("google");
    const r = await call<{ url: string }>("POST", "/_p/account/google/start", {
      ...(props.redirect ? { redirect: props.redirect } : {}),
    });
    if (r.ok && r.data) return window.location.assign(r.data.url);
    setBusy(null);
    setError(t(m, r.code === "too_many_attempts" ? "account.too_many" : "account.google_failed"));
  }

  let note: HTMLParagraphElement | undefined;
  onMount(() => note?.focus());

  return (
    <HydratedControls class="grid gap-5">
      <Show when={props.note}>
        {(kind) => (
          <p
            ref={note}
            tabindex="-1"
            data-testid="google-note"
            class={`rounded-md p-3 text-sm ${
              kind() === "confirm" ? "bg-identity-wash" : "border border-sale/40 text-sale"
            }`}
          >
            {t(m, NOTES[kind()])}
          </p>
        )}
      </Show>
      <form class="grid gap-3" noValidate onSubmit={sendLink} aria-describedby="sign-in-status">
        <TextField
          label={t(m, "account.email")}
          type="email"
          name="email"
          autocomplete="email"
          required
          value={email()}
          onChange={setEmail}
        />
        <Button type="submit" variant="primary" loading={busy() === "link"}>
          {t(m, "account.send_link")}
        </Button>
      </form>

      <div id="sign-in-status" aria-live="polite">
        <Show when={sent()}>
          <p role="status" class="rounded-md bg-identity-wash p-3 text-sm">
            {sent()}
          </p>
        </Show>
        <Show when={error()}>
          <p role="alert" class="rounded-md border border-sale/40 p-3 text-sm text-sale">
            {error()}
          </p>
        </Show>
      </div>

      <Show when={props.google}>
        <div class="grid gap-3">
          <p class="flex items-center gap-3 text-xs text-muted-foreground before:h-px before:flex-1 before:bg-border after:h-px after:flex-1 after:bg-border">
            {t(m, "account.or")}
          </p>
          <Button
            variant="secondary"
            aria-describedby="google-first"
            loading={busy() === "google"}
            onClick={toGoogle}
          >
            <Show when={busy() !== "google"}>
              <GoogleLogo />
            </Show>
            {t(m, "account.google_button")}
          </Button>
          <p id="google-first" class="text-xs text-muted-foreground">
            {t(m, "account.google_first")}
          </p>
        </div>
      </Show>

      <details class="rounded-md border border-border p-3">
        <summary class="cursor-pointer text-sm font-semibold">
          {t(m, "account.with_password")}
        </summary>
        <form class="mt-3 grid gap-3" noValidate onSubmit={signIn}>
          <TextField
            label={t(m, "account.email")}
            type="email"
            name="username"
            autocomplete="username"
            required
            value={email()}
            onChange={setEmail}
          />
          <TextField
            label={t(m, "account.password")}
            type="password"
            name="password"
            autocomplete="current-password"
            required
            value={password()}
            onChange={setPassword}
          />
          <Button type="submit" variant="secondary" loading={busy() === "password"}>
            {t(m, "account.sign_in_button")}
          </Button>
        </form>
      </details>
    </HydratedControls>
  );
}
