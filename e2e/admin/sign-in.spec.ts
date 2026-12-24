import { expect, test } from "@playwright/test";
import { testContext } from "../rate-client";
import { useEnglish } from "./support.ts";

test("a sign-in link by email leads where the person was going, and never to another site", async ({
  browser,
}) => {
  const signedOut = await (await testContext(browser)).newPage();
  await useEnglish(signedOut);
  await signedOut.route("**/api/auth/sign-in/magic-link", (route) =>
    route.fulfill({ json: { status: true } }),
  );
  const destination = async (address: string) => {
    await signedOut.goto(address);
    await signedOut.getByLabel("Email").fill("nobody@example.test");
    const asked = signedOut.waitForRequest("**/api/auth/sign-in/magic-link");
    await signedOut.getByRole("button", { name: "Email me a sign-in link" }).click();
    return (await asked).postDataJSON().callbackURL;
  };
  const order = "/orders/9751aeac-a78d-4c54-8807-4e903e22b316?shop=0818f589";
  expect(await destination(order)).toBe(order);
  for (const foreign of ["//evil.example/x", "https://evil.example/x"])
    expect(await destination(`/login?next=${encodeURIComponent(foreign)}`), foreign).toBe("/");
  await signedOut.context().close();
});
