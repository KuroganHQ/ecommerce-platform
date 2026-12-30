import { BASELINE_SECTIONS, COMPONENT_SECTION } from "../../../packages/theme-kit/src/lint.ts";
import { source } from "./facts.ts";
import { answers, bodies, changedFiles, order } from "./sample-bodies.ts";

const kept = [...BASELINE_SECTIONS, COMPONENT_SECTION].map((f) => `\`${f}\``).join(", ");
const DELETING = `Some files cannot be deleted, and the request gets \`422 invalid_files\`: those that are \`locked\`, \`theme.tokens.json\`, and ${kept}.`;
const NOTES: Record<string, string> = { check_theme_code: DELETING, save_theme_code: DELETING };

const TITLES: Record<string, string> = {
  category_tree: "List categories",
  category_size_guide: "Get the size guide of categories",
  complete_upload: "Finish an upload",
  create_upload: "Start an upload",
  list_levels: "List stock",
  update_settings: "Change how stock is kept",
  adjust: "Correct the stock",
  list_movements: "List stock movements",
  e_invoice: "Get the e-invoice",
  invoice_url: "Get the invoice PDF",
  label_url: "Get the label PDF",
  put_menu: "Save a menu",
  deliver: "Mark as delivered",
  ship: "Mark as shipped",
  start_processing: "Start packing",
  returned_to_sender: "Mark as returned to the sender",
  update_address: "Change the delivery address",
  upsert_prices: "Set prices",
  price_history: "Get the price history",
  list_shipping: "List shipping methods",
  get_shipping: "Get a shipping method",
  get_look: "Get the look",
  list_presets: "List presets",
  list_revisions: "List versions",
  get_revision: "Get a version",
  fork: "Make your own copy of the default theme",
  switch_preset: "Change the preset",
  reset: "Start again from the default theme",
  upload: "Upload a version",
  revision_diff: "Compare a version with its parent",
  preview: "Get a preview link",
  source: "Download the source of a version",
  theme_code: "Read the files of a version",
  theme_code_file: "Read one file as base64",
  check_theme_code: "Check changed files without saving them",
  save_theme_code: "Save changed files as a new version",
  receive_withdrawal: "Receive the returned goods",
  withdrawal_proof: "Accept the proof of sending",
};

export interface Schema {
  $ref?: string;
  type?: string | string[];
  format?: string;
  description?: string;
  example?: unknown;
  enum?: unknown[];
  properties?: Record<string, Schema>;
  required?: string[];
  items?: Schema;
  oneOf?: Schema[];
  allOf?: Schema[];
  additionalProperties?: Schema | boolean;
}
interface Parameter {
  name: string;
  in: "path" | "query" | "header";
  required?: boolean;
  description?: string;
  schema: Schema;
}
interface Answer {
  description?: string;
  content?: Record<string, { schema?: Schema }>;
}
export interface Operation {
  operationId: string;
  summary?: string;
  description?: string;
  parameters?: Parameter[];
  requestBody?: { content: Record<string, { schema: Schema }> };
  responses: Record<string, Answer>;
  security?: Record<string, string[]>[];
}
interface Spec {
  paths: Record<string, Record<string, Operation>>;
  components: { schemas: Record<string, Schema> };
}
export interface Route {
  method: string;
  path: string;
  scopes: string[];
  operation: Operation;
}
export interface Page {
  id: string;
  title: string;
  description: string;
  markdown: string;
}

const PREFIX = "/admin/v1/";
const LONG_ANSWER = 45;
const spec = JSON.parse(source("openapi.json")) as Spec;

export const scopes = (spec.components.schemas.ApiScope?.enum ?? []) as string[];
if (scopes.length === 0) throw new Error("openapi.json has no ApiScope");

export const routes: Route[] = Object.entries(spec.paths).flatMap(([path, methods]) =>
  Object.entries(methods).flatMap(([method, operation]) => {
    const named = (operation.security ?? []).flatMap((s) => s.api_key ?? []);
    return named.length === 0
      ? []
      : [{ method: method.toUpperCase(), path, scopes: [...new Set(named)], operation }];
  }),
);

export const exchange = spec.paths["/oauth/token"]?.post;

function resolve(schema: Schema): Schema {
  if (schema.$ref) {
    const target = spec.components.schemas[schema.$ref.split("/").at(-1) ?? ""];
    if (!target) throw new Error(`openapi.json has no ${schema.$ref}`);
    return resolve({ ...target, ...(schema.description && { description: schema.description }) });
  }
  if (schema.allOf) {
    const parts = schema.allOf.map(resolve);
    return {
      type: "object",
      ...(schema.description && { description: schema.description }),
      properties: Object.assign({}, schema.properties, ...parts.map((p) => p.properties)),
      required: [...(schema.required ?? []), ...parts.flatMap((p) => p.required ?? [])],
    };
  }
  const choices = schema.oneOf?.filter((s) => s.type !== "null");
  if (choices?.length === 1 && choices[0])
    return resolve({
      ...choices[0],
      ...(schema.description && { description: schema.description }),
    });
  return schema;
}

const typesOf = (schema: Schema) => [schema.type ?? []].flat().filter((t) => t !== "null");

const NUMBERS: Record<string, number> = {
  status: 200,
  on_hand: 24,
  on_hand_after: 24,
  reserved: 2,
  reserved_after: 2,
  available: 22,
  total: 42,
  position: 0,
};
const ID = "0199f3a2-7c1e-7d40-9b5a-3f2e8c6d1a70";
const WORDS: Record<string, string> = {
  currency: "CZK",
  country: "CZ",
  locale: "cs",
  language: "cs",
  default_locale: "cs",
  email: "jana@example.com",
  phone: "+420601123456",
  name: "Tričko Basic",
  title: "Tričko Basic",
  slug: "tricko-basic",
  sku: "TS-RED-M",
  number: "20260042",
  url: "https://shop.example.com/tricko-basic",
  href: "/c/tricka",
  city: "Praha",
  street: "Dlouhá 12",
  postal_code: "11000",
  code: "summer",
  key: "material",
  label: "Material",
  brand: "Lnen",
  formatted: "1 290,00 Kč",
  text: "Hello",
  q: "Praha",
  path: "public/favicon.svg",
  image: "https://media.example.com/shirt-640.avif",
  actor: "key:0199f3a2-7c1e-7d40-9b5a-3f2e8c6d1a70",
  detail: "one line is out of stock",
  note: "Counted by hand",
  from_path: "/old-shirt",
  to_path: "/p/tricko-basic",
};

function sample(input: Schema, name: string, seen: string[] = []): unknown {
  if (input.$ref && seen.includes(input.$ref)) return undefined;
  const inside = input.$ref ? [...seen, input.$ref] : seen;
  const schema = resolve(input);
  if (schema.example !== undefined) return schema.example;
  if (schema.enum) return schema.enum[0];
  if (schema.oneOf) return sample(schema.oneOf[0] ?? {}, name, inside);
  const [type] = typesOf(schema);
  if (schema.properties) {
    const entries = Object.entries(schema.properties).map(([key, value]) => [
      key,
      sample(value, key, inside),
    ]);
    return Object.fromEntries(entries.filter(([, value]) => value !== undefined));
  }
  if (type === "array") {
    const item = sample(schema.items ?? {}, name.replace(/s$/, ""), inside);
    return item === undefined ? [] : [item];
  }
  if (type === "object") {
    if (typeof schema.additionalProperties !== "object") return {};
    return { cs: sample(schema.additionalProperties, name, inside) };
  }
  if (type === "integer") return NUMBERS[name] ?? (name.endsWith("_minor") ? 129000 : 1);
  if (type === "number") return 1.5;
  if (type === "boolean") return true;
  if (schema.format === "uuid") return ID;
  if (schema.format === "date-time") return "2026-11-02T09:30:00Z";
  if (schema.format === "date") return "2026-11-02";
  return WORDS[name] ?? "…";
}

const withoutDecisionNumbers = (text = "") =>
  text
    .replace(/\s*\((?:spec\s*)?(?:§[\d.]+|A\d+)(?:,\s*(?:§[\d.]+|A\d+))*\)/g, "")
    .replace(/: M1 has no financial\s+edits, A13/, "")
    .trim();

const line = (text = "") =>
  withoutDecisionNumbers(text)
    .replace(/\s*\n\s*/g, " ")
    .replaceAll("|", "\\|");

function typeName(input: Schema): string {
  const schema = resolve(input);
  if (schema.enum) return schema.enum.map((v) => `\`${v}\``).join(", ");
  if (schema.oneOf) return "one of several shapes";
  const [type = "any"] = typesOf(schema);
  if (type === "array") {
    const item = typeName(schema.items ?? {});
    return item.startsWith("`") ? `list of ${item}` : `list of ${item}s`;
  }
  if (type === "string" && schema.format === "uuid") return "id";
  if (type === "string" && schema.format) return schema.format;
  return type;
}

interface Field {
  name: string;
  type: string;
  required: boolean;
  description: string;
}

function fields(input: Schema, prefix = "", seen: string[] = []): Field[] {
  if (input.$ref && seen.includes(input.$ref)) return [];
  const inside = input.$ref ? [...seen, input.$ref] : seen;
  const schema = resolve(input);
  if (schema.oneOf) {
    const all = schema.oneOf.flatMap((s) => fields(s, prefix, inside));
    return [...new Map(all.map((f) => [f.name, { ...f, required: false }])).values()];
  }
  return Object.entries(schema.properties ?? {}).flatMap(([name, value]) => {
    const own = resolve(value);
    const list = typesOf(own)[0] === "array";
    const at = `${prefix}${name}${list ? "[]" : ""}`;
    return [
      {
        name: at,
        type: typeName(value),
        required: schema.required?.includes(name) ?? false,
        description: line(own.description ?? (list ? resolve(own.items ?? {}).description : "")),
      },
      ...fields(list ? (own.items ?? {}) : value, `${at}.`, inside),
    ];
  });
}

function table(rows: Field[]): string {
  return [
    "| Name | Type | Meaning |",
    "|---|---|---|",
    ...rows.map(
      (f) =>
        `| \`${f.name}\` | ${f.type}${f.required ? ", **required**" : ""} | ${f.description} |`,
    ),
  ].join("\n");
}

const humanize = (text: string) => {
  const words = text.replace(/[_-]/g, " ");
  return words.charAt(0).toUpperCase() + words.slice(1);
};

const titleOf = ({ operationId }: Operation) => TITLES[operationId] ?? humanize(operationId);

const json = (value: unknown) => `\`\`\`json\n${JSON.stringify(value, null, 2)}\n\`\`\``;

export function bodyOf({ operation }: Route): { type: string; schema: Schema } | undefined {
  const [type, body] = Object.entries(operation.requestBody?.content ?? {})[0] ?? [];
  return type && body ? { type, schema: body.schema } : undefined;
}

const withPlaceholders = (path: string) =>
  path.replaceAll(/([\w-]+)\/\{(\w+)\}/g, (_, before: string, name: string) => {
    const one = before.replace(/ies$/, "y").replace(/s$/, "").replaceAll("-", "_");
    return `${before}/${(name === "id" ? `${one}_id` : name).toUpperCase()}`;
  });

export const repeatable = ({ operation }: Route) =>
  operation.parameters?.some((p) => p.name === "Idempotency-Key") ?? false;

const PREPARED: Record<string, string> = {
  create_order: `ORDER='${JSON.stringify(order, null, 2)}'
NEW=$(curl -s "$API/admin/v1/orders/preview" \\
  -H "Authorization: Bearer $KEY" \\
  -H "Content-Type: application/json" \\
  -d "$ORDER" |
  jq --argjson order "$ORDER" '{
    order: $order,
    total_minor: .checkout.totals.total.amount_minor,
    currency: .checkout.totals.total.currency
  }')`,
  save_theme_code: `FILES='${JSON.stringify(changedFiles, null, 2)}'
NEW=$(curl -s "$API/admin/v1/themes/revisions/REVISION_ID/code" \\
  -H "Authorization: Bearer $KEY" |
  jq --argjson files "$FILES" '{ state: .state, note: "A note about us", files: $files }')`,
};

export function preparation(route: Route): string | undefined {
  if (!repeatable(route)) return undefined;
  return ["ONCE=$(uuidgen)", PREPARED[route.operation.operationId]].filter(Boolean).join("\n");
}

export function command(route: Route): string {
  const { method, path, operation } = route;
  const body = bodyOf(route);
  const asked = (operation.parameters ?? [])
    .filter((p) => p.in === "query" && p.required)
    .map(
      (p) => `${p.name}=${/_id$/.test(p.name) ? p.name.toUpperCase() : sample(p.schema, p.name)}`,
    );
  const query = asked.length > 0 ? `?${asked.join("&")}` : "";
  const lines = [`"$API${withPlaceholders(path)}${query}"`, '-H "Authorization: Bearer $KEY"'];
  if (repeatable(route)) lines.push('-H "Idempotency-Key: $ONCE"');
  if (PREPARED[operation.operationId]) {
    lines.push('-H "Content-Type: application/json"', '-d "$NEW"');
  } else if (body?.type === "application/json") {
    const value = bodies[operation.operationId];
    if (value === undefined) throw new Error(`sample-bodies.ts has no ${operation.operationId}`);
    lines.push(`-H "Content-Type: application/json"`, `-d '${JSON.stringify(value, null, 2)}'`);
  } else if (body) {
    lines.push(`-H "Content-Type: ${body.type}"`, "--data-binary @theme.tar.gz");
  }
  const flags = method === "GET" || (method === "POST" && body) ? "" : `-X ${method} `;
  return `curl ${flags}${lines.join(" \\\n  ")}`;
}

/** The answer that a schema alone would get wrong: values that belong together. */
export function sampleAnswer({ operation }: Route, schema: Schema): unknown {
  const made = sample(schema, "");
  const known = answers[operation.operationId];
  return known ? { ...(made as object), ...known } : made;
}

function answer(route: Route): string {
  const { operation } = route;
  const [status = "", ok] =
    Object.entries(operation.responses).find(([code]) => code.startsWith("2")) ?? [];
  const [type, content] = Object.entries(ok?.content ?? {})[0] ?? [];
  if (!content?.schema) return `Answers \`${status}\` without a body.`;
  if (type !== "application/json") return `Answers \`${status}\` with \`${type}\`.`;
  const shown = json(sampleAnswer(route, content.schema));
  return shown.split("\n").length <= LONG_ANSWER
    ? `Answers \`${status}\`:\n\n${shown}`
    : `Answers \`${status}\`:\n\n<details>\n<summary>Example of the answer</summary>\n\n${shown}\n\n</details>`;
}

function refusals({ operation }: Route): string {
  const named = Object.entries(operation.responses).filter(
    ([code, r]) => code >= "400" && r.description,
  );
  if (named.length === 0) return "";
  const rows = named.map(
    ([code, r]) =>
      `- \`${code}\`: ${withoutDecisionNumbers(r.description).replaceAll(" | ", ", ")}`,
  );
  return `Can refuse with:\n\n${rows.join("\n")}`;
}

function onlyIn(answer: Schema, body: Schema, prefix = ""): string[] {
  const known = resolve(body).properties ?? {};
  return Object.entries(resolve(answer).properties ?? {}).flatMap(([name, value]) => {
    const taken = known[name];
    if (!taken) return [`${prefix}${name}`];
    const [inside, sent] = [resolve(value), resolve(taken)];
    return inside.items
      ? onlyIn(inside.items, sent.items ?? {}, `${prefix}${name}[].`)
      : onlyIn(inside, sent, `${prefix}${name}.`);
  });
}

function refusedFields(route: Route): string {
  const read = routes.find((r) => r.path === route.path && r.method === "GET");
  const answered = read?.operation.responses["200"]?.content?.["application/json"]?.schema;
  const body = bodyOf(route);
  if (route.method !== "PUT" || !answered || !body) return "";
  const names = onlyIn(answered, body.schema).toSorted();
  return names.length === 0
    ? ""
    : `The answer of \`GET\` also has ${names.map((n) => `\`${n}\``).join(", ")}. Leave them out: this request refuses them.`;
}

function section(route: Route): string {
  const { method, path, operation, scopes: named } = route;
  const text = withoutDecisionNumbers(
    [operation.summary, operation.description].filter(Boolean).join("\n\n"),
  );
  const parameters = (operation.parameters ?? [])
    .filter((p) => p.name !== "X-Tenant-Id")
    .map((p) => ({
      name: p.name,
      type: typeName(p.schema),
      required: p.required ?? p.in === "path",
      description: line(p.description),
    }));
  const body = bodyOf(route);
  const inBody = body?.type === "application/json" ? fields(body.schema) : [];
  return [
    `## ${titleOf(operation)}`,
    `\`${method} ${path}\``,
    `Scope: ${named.map((s) => `\`${s}\``).join(" or ")}`,
    text,
    parameters.length > 0 && `**Parameters**\n\n${table(parameters)}`,
    inBody.length > 0 && `**Body**\n\n${table(inBody)}`,
    refusedFields(route),
    repeatable(route) && repeat(route),
    `\`\`\`bash\n${command(route)}\n\`\`\``,
    answer(route),
    refusals(route),
    NOTES[operation.operationId],
  ]
    .filter(Boolean)
    .join("\n\n");
}

const resourceOf = (path: string) => path.slice(PREFIX.length).split("/")[0] ?? "";

export interface Resource {
  slug: string;
  title: string;
  area: string;
  routes: Route[];
}

export const resources: Resource[] = [...new Set(routes.map((r) => resourceOf(r.path)))].map(
  (slug) => {
    const own = routes.filter((r) => resourceOf(r.path) === slug);
    return {
      slug,
      title: humanize(slug),
      area: own[0]?.scopes[0]?.split(":")[0] ?? "",
      routes: own,
    };
  },
);

const repeat = (route: Route) => `**Safe to repeat.** Prepare the request once:

\`\`\`bash
${preparation(route)}
\`\`\`

Then send it. If you get no answer, send exactly this command again, without preparing it again. See [Repeat a request safely](/api/requests/#repeat-a-request-safely).`;

const INTRO =
  "The samples use `$API` and `$KEY` from [First request](/api/). Words in capitals, such as `PRODUCT_ID`, stand for something of your shop.";

export const referencePages = (): Page[] =>
  resources.map(({ slug, title, routes: own }) => ({
    id: `reference/${slug}`,
    title,
    description: `Every request a key can make to /admin/v1/${slug}.`,
    markdown: [INTRO, ...own.map(section)].join("\n\n"),
  }));
