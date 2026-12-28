import { expect, test } from "vitest";
import { app } from "./app.ts";

const list = async () => {
  const res = await app.request("/balikovna-points/balikovny.xml");
  return { status: res.status, text: await res.text() };
};
const state = (body: unknown) =>
  app.request("/balikovna-points/_state", { method: "POST", body: JSON.stringify(body) });

test("the list has the format of the Post, a point can close and the server can fail", async () => {
  const { text } = await list();
  expect(text).toContain("<PSC>10002</PSC>");
  expect(text).toContain("<NAZEV>Praha 10 Květinářství &amp; dárky</NAZEV>");
  expect(text).toContain('<den name="Pondělí"><od_do><od>08:00</od><do>12:00</do></od_do>');
  await state({ closed: ["10002"] });
  expect((await list()).text).not.toContain("<PSC>10002</PSC>");
  await state({ down: true });
  expect((await list()).status).toBe(502);
  await state({});
  expect((await list()).text).toBe(text);
});
