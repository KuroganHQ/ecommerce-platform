import { getCollection } from "astro:content";
import type { APIRoute, GetStaticPaths } from "astro";

export const getStaticPaths: GetStaticPaths = async () =>
  (await getCollection("docs")).map(({ id, data, body }) => ({
    params: { page: id || "index" },
    props: { text: `# ${data.title}\n\n${body?.trim()}\n` },
  }));

export const GET: APIRoute<{ text: string }> = ({ props }) => new Response(props.text);
