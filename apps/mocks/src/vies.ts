import type { Hono } from "hono";

/**
 * VIES `check-vat-number`. The last digit of the number picks the answer: 0 = not valid,
 * 9 = the member state is down, 8 = slower than the shop waits, any other = valid.
 */
export function viesRoutes(app: Hono) {
  app.post("/vies/rest-api/check-vat-number", async (c) => {
    const body: unknown = await c.req.json().catch(() => null);
    const { countryCode, vatNumber } = (body ?? {}) as Record<string, unknown>;
    if (typeof countryCode !== "string" || typeof vatNumber !== "string")
      return c.json({ actionSucceed: false, errorWrappers: [{ error: "INVALID_INPUT" }] });
    const last = vatNumber.replace(/\D/g, "").at(-1);
    if (last === "9")
      return c.json({ actionSucceed: false, errorWrappers: [{ error: "MS_UNAVAILABLE" }] });
    if (last === "8") await new Promise((resolve) => setTimeout(resolve, 5000));
    return c.json({
      countryCode,
      vatNumber,
      requestDate: new Date().toISOString(),
      valid: last !== "0",
      requestIdentifier: "",
      name: "---",
      address: "---",
    });
  });
}
