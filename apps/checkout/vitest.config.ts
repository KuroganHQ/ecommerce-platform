import solid from "@astrojs/solid-js";
import { getViteConfig } from "astro/config";

export default getViteConfig(
  { test: { name: "checkout", include: ["src/**/*.test.ts"] } },
  { configFile: false, integrations: [solid()] },
);
