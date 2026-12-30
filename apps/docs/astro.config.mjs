import starlight from "@astrojs/starlight";
import { defineConfig } from "astro/config";
import { sidebar } from "./scripts/sidebar.ts";

export default defineConfig({
  site: process.env.DOCS_ORIGIN || "http://developers.localhost:8080",
  integrations: [
    starlight({
      title: "Developers",
      favicon: "/favicon.svg",
      customCss: ["@fontsource-variable/onest", "./src/styles/docs.css"],
      components: { PageTitle: "./src/components/PageTitle.astro" },
      sidebar,
    }),
  ],
});
