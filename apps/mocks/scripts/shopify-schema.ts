import { execFileSync } from "node:child_process";
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import {
  buildClientSchema,
  getIntrospectionQuery,
  getNamedType,
  type IntrospectionQuery,
  isAbstractType,
  isEnumType,
  isInterfaceType,
  isObjectType,
  isScalarType,
  isUnionType,
  parse,
  specifiedScalarTypes,
  TypeInfo,
  validate,
  visit,
  visitWithTypeInfo,
} from "graphql";

const version = process.argv[2];
if (!version) throw new Error("usage: node apps/mocks/scripts/shopify-schema.ts <API version>");

const root = new URL("../../../", import.meta.url);
const queries = new URL("crates/commerce/src/moving/shopify/queries/", root);
const answer = await fetch(`https://shopify.dev/admin-graphql-direct-proxy/${version}`, {
  method: "POST",
  headers: { "content-type": "application/json" },
  body: JSON.stringify({ query: getIntrospectionQuery({ descriptions: false }) }),
});
if (!answer.ok) throw new Error(`shopify.dev answered ${answer.status}`);
const { data } = (await answer.json()) as { data: IntrospectionQuery };
const schema = buildClientSchema(data, { assumeValid: true });

const used = new Map<string, Set<string>>();
const args = new Set<string>();
const use = (type: string, field?: string) => {
  const fields = used.get(type) ?? new Set();
  if (field) fields.add(field);
  used.set(type, fields);
};
for (const file of readdirSync(queries).sort()) {
  const document = parse(readFileSync(new URL(file, queries), "utf8"));
  const errors = validate(schema, document);
  if (errors.length) throw new Error(`${file}: ${errors.map((e) => e.message).join("; ")}`);
  const info = new TypeInfo(schema);
  visit(
    document,
    visitWithTypeInfo(info, {
      Field() {
        const parent = info.getParentType();
        const field = info.getFieldDef();
        if (!parent || !field || field.name.startsWith("__")) return;
        use(parent.name, field.name);
        const type = getNamedType(field.type);
        use(type.name);
        if (isAbstractType(type) && type.name !== "Node")
          for (const t of schema.getPossibleTypes(type)) use(t.name);
      },
      Argument(node) {
        const arg = info.getArgument();
        if (!arg) throw new Error(`${file}: ${node.name.value}`);
        use(getNamedType(arg.type).name);
        args.add(`${info.getFieldDef()?.name}.${arg.name}`);
      },
      InlineFragment(node) {
        if (node.typeCondition) use(node.typeCondition.name.value);
      },
    }),
  );
}
for (const [name, fields] of [...used]) {
  const type = schema.getType(name);
  if (isInterfaceType(type) && name !== "Node")
    for (const t of schema.getPossibleTypes(type)) for (const f of fields) use(t.name, f);
}

const out = [`# Shopify Admin API ${version}: what the queries of moving/shopify use.`];
for (const name of [...used.keys()].sort()) {
  const type = schema.getType(name);
  const fields = [...(used.get(name) ?? [])].sort();
  if (isScalarType(type)) {
    if (!specifiedScalarTypes.some((s) => s.name === name)) out.push(`scalar ${name}`);
  } else if (isEnumType(type)) {
    out.push(
      `enum ${name} {\n${type
        .getValues()
        .map((v) => `  ${v.name}`)
        .join("\n")}\n}`,
    );
  } else if (isUnionType(type)) {
    out.push(
      `union ${name} = ${type
        .getTypes()
        .map((t) => t.name)
        .join(" | ")}`,
    );
  } else if (isObjectType(type) || isInterfaceType(type)) {
    const lines = fields.map((f) => {
      const field = type.getFields()[f];
      if (!field) throw new Error(`${name}.${f}`);
      const taken = field.args
        .filter((a) => args.has(`${f}.${a.name}`))
        .map((a) => `${a.name}: ${a.type}`)
        .join(", ");
      return `  ${f}${taken ? `(${taken})` : ""}: ${field.type}`;
    });
    const parents = type.getInterfaces().filter((i) => used.has(i.name));
    const implementing = parents.length
      ? ` implements ${parents.map((i) => i.name).join(" & ")}`
      : "";
    const kind = isObjectType(type) ? "type" : "interface";
    out.push(
      `${kind} ${name}${implementing} {\n${lines.length ? lines.join("\n") : "  _: Boolean"}\n}`,
    );
  }
}
out.push("schema {\n  query: QueryRoot\n}");
const file = fileURLToPath(new URL("fixtures/shopify/schema.graphql", root));
writeFileSync(file, `${out.join("\n\n")}\n`);
execFileSync("pnpm", ["exec", "biome", "format", "--write", file], { stdio: "inherit" });
