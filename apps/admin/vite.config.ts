import { flatten } from "@solid-primitives/i18n";
import tailwindcss from "@tailwindcss/vite";
import type { Plugin } from "vite";
import solid from "vite-plugin-solid";
import { defineConfig } from "vitest/config";
import { cs } from "./src/i18n/cs.ts";
import { en } from "./src/i18n/en.ts";
import { sk } from "./src/i18n/sk.ts";

// Dev: `pnpm --filter @platform/admin dev` against the Docker stack. Better Auth is reached on
// the admin origin (`/api/auth/*`, see docker/caddy/Caddyfile), so the dev server proxies it;
// the auth service must trust the dev origin (its ADMIN_ORIGIN) for sign-in to work.
const authTarget = process.env.ADMIN_AUTH_PROXY ?? "http://auth.localhost:8080";

const dictionaries = [cs, sk, en].map((d): Record<string, unknown> => flatten(d));

const pageNames: Plugin = {
  name: "page-names",
  transform: {
    filter: { id: /\/src\/lib\/nav\.ts$/ },
    handler(code) {
      const names = Object.fromEntries(
        Array.from(code.matchAll(/\blabel: "([^"]+)"/g), ([, key = ""]) => [
          key,
          dictionaries.map((d) => d[key]),
        ]),
      );
      return { code: `${code}\nconst PAGE_NAMES = ${JSON.stringify(names)};\n`, map: null };
    },
  },
};

export default defineConfig({
  plugins: [solid(), tailwindcss(), pageNames],
  server: {
    proxy: { "/api/auth": { target: authTarget, changeOrigin: true } },
  },
  build: { target: "es2022", sourcemap: true },
  test: {
    environment: "node",
    include: ["src/**/*.test.ts"],
  },
});
