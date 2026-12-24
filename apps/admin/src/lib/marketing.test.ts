import { describe, expect, it } from "vitest";
import {
  blankCondition,
  blankContent,
  blankEmailBlock,
  blockValid,
  type Condition,
  campaignInput,
  campaignTimes,
  contentProblem,
  EMAIL_BLOCK_TYPES,
  type EmailBlock,
  finishedContent,
  fromCondition,
  parseEmails,
  resultsKnown,
  splitList,
  starterContent,
  stillSending,
  toCondition,
  toRules,
  withBucketPictures,
} from "./marketing.ts";

describe("segment rules", () => {
  it("maps every condition to the API and back", () => {
    const conditions: Condition[] = [
      { field: "locale", locales: ["cs", "sk"] },
      { field: "market", market_ids: ["m1"] },
      { field: "purchased_category", category_ids: ["c1"] },
      { field: "purchased_brand", brands: ["Nike", "Adidas"] },
      { field: "order_count", min: 2, max: undefined },
      { field: "total_spent", currency: "EUR", min_minor: 1050, max_minor: undefined },
      { field: "engaged", days: 30 },
      { field: "affinity", dim: "category", keys: ["c1"] },
      { field: "affinity", dim: "brand", keys: ["Nike"] },
    ];
    for (const c of conditions) expect(toCondition(fromCondition(c))).toEqual(c);
    const dated = toCondition(
      fromCondition({ field: "subscribed", after: "2026-01-01T10:00:00Z" }),
    );
    expect(dated).toEqual({
      field: "subscribed",
      after: "2026-01-01T10:00:00.000Z",
      before: undefined,
    });
  });

  it("converts amounts in major units to minor units", () => {
    const f = { ...blankCondition("total_spent", "CZK"), min: "1 299,50", max: "5000" };
    expect(toCondition(f)).toEqual({
      field: "total_spent",
      currency: "CZK",
      min_minor: 129950,
      max_minor: 500000,
    });
    expect(fromCondition({ field: "total_spent", currency: "CZK", min_minor: 129950 }).min).toBe(
      "1299.50",
    );
  });

  it("rejects incomplete, reversed or out-of-range conditions", () => {
    expect(toCondition(blankCondition("locale"))).toBeNull();
    expect(toCondition(blankCondition("order_count"))).toBeNull();
    expect(toCondition({ ...blankCondition("order_count"), min: "5", max: "2" })).toBeNull();
    expect(toCondition({ ...blankCondition("order_count"), min: "-1" })).toBeNull();
    expect(toCondition({ ...blankCondition("total_spent"), min: "abc" })).toBeNull();
    expect(toCondition({ ...blankCondition("engaged"), days: "366" })).toBeNull();
    expect(toCondition(blankCondition("engaged"))).toEqual({ field: "engaged", days: 30 });
    expect(toCondition({ ...blankCondition("purchased_brand"), text: " , " })).toBeNull();
  });

  it("builds rules or points at the first incomplete condition", () => {
    const ok = { ...blankCondition("locale"), ids: ["cs"] };
    expect(toRules("any", [ok])).toEqual({
      rules: { match: "any", conditions: [{ field: "locale", locales: ["cs"] }] },
    });
    expect(toRules("all", [ok, blankCondition("market")])).toEqual({ invalid: 1 });
    expect(toRules("all", [])).toEqual({ rules: { match: "all", conditions: [] } });
    expect(splitList(" a, b ,,c ")).toEqual(["a", "b", "c"]);
  });
});

describe("campaign content", () => {
  it("starts every block type blank and invalid", () => {
    for (const type of EMAIL_BLOCK_TYPES) {
      const b = blankEmailBlock(type);
      expect(b.type).toBe(type);
      expect(blockValid(b)).toBe(type === "personalized_products");
    }
  });

  it("checks blocks like the API", () => {
    expect(blockValid({ type: "text", html: "<p><br></p>" })).toBe(false);
    expect(blockValid({ type: "text", html: "<p>Hi</p>" })).toBe(true);
    expect(blockValid({ type: "button", label: "Shop", href: "/c/tricka" })).toBe(true);
    expect(blockValid({ type: "button", label: "Shop", href: "javascript:alert(1)" })).toBe(false);
    expect(blockValid({ type: "personalized_products", limit: 9 })).toBe(false);
    const ids = Array.from({ length: 13 }, (_, i) => String(i));
    expect(blockValid({ type: "product_grid", product_ids: ids })).toBe(false);
  });

  it("reports the first problem and ignores untouched languages", () => {
    expect(contentProblem({ cs: blankContent(), sk: blankContent() })).toEqual({
      kind: "no_content",
    });
    expect(contentProblem({ cs: { ...blankContent(), subject: "Hi" } })).toEqual({
      kind: "blocks",
      locale: "cs",
    });
    const heading = { type: "heading" as const, text: "" };
    expect(contentProblem({ cs: { subject: "Hi", blocks: [heading] } })).toEqual({
      kind: "block",
      locale: "cs",
      index: 0,
    });
    const good = { subject: "Hi", preheader: "", blocks: [{ ...heading, text: "Autumn" }] };
    expect(contentProblem({ cs: good, en: blankContent() })).toBeNull();
  });

  it("sends explicit fields only and drops empty languages", () => {
    const body = campaignInput(" Autumn ", "", {
      cs: {
        subject: " Hi ",
        preheader: "",
        blocks: [{ type: "image", asset_id: "a1", alt: "x", href: "" }],
      },
      en: blankContent(),
    });
    const both = campaignInput("x", "s1", {
      sk: { subject: "Ahoj", blocks: [{ type: "heading", text: "A" }] },
      cs: { subject: "Ahoj", blocks: [{ type: "heading", text: "A" }] },
    });
    expect(Object.keys(both.content)).toEqual(["cs", "sk"]);
    expect(both.segment_id).toBe("s1");
    expect(body).toEqual({
      name: "Autumn",
      segment_id: null,
      content: {
        cs: { subject: "Hi", preheader: "", blocks: [{ type: "image", asset_id: "a1", alt: "x" }] },
      },
    });
  });

  it("parses 1-5 test recipients", () => {
    expect(parseEmails("a@x.cz, b@y.sk\nc@z.com a@x.cz")).toEqual(["a@x.cz", "b@y.sk", "c@z.com"]);
    expect(parseEmails("")).toBeNull();
    expect(parseEmails("not-an-email")).toBeNull();
    expect(parseEmails("1@x.cz 2@x.cz 3@x.cz 4@x.cz 5@x.cz 6@x.cz")).toBeNull();
  });
});

describe("a new campaign", () => {
  it("starts with a heading, a text and products, and only the first two are left to write", () => {
    const start = starterContent();
    expect(start.blocks.map((b) => b.type)).toEqual(["heading", "text", "personalized_products"]);
    expect(start.blocks.map(blockValid)).toEqual([false, false, true]);
    expect(starterContent().blocks).not.toBe(start.blocks);
  });
});

describe("languages of a campaign", () => {
  const written = {
    subject: "Zľavy",
    preheader: "",
    blocks: starterContent().blocks.map((b) =>
      b.type === "heading"
        ? { ...b, text: "Zľavy" }
        : b.type === "text"
          ? { ...b, html: "<p>Ahoj</p>" }
          : b,
    ),
  };
  it("a language with only the starter blocks is left out, so one language is enough", () => {
    const content = { cs: starterContent(), sk: written, en: blankContent() };
    expect(contentProblem(content)).toBeNull();
    expect(Object.keys(campaignInput("Zľavy", "", content).content)).toEqual(["sk"]);
  });
  it("own text makes a language count, whichever block it is in", () => {
    const own = (patch: (b: EmailBlock) => EmailBlock) => ({
      ...starterContent(),
      blocks: starterContent().blocks.map(patch),
    });
    const heading = own((b) => (b.type === "heading" ? { ...b, text: "x" } : b));
    const products = own((b) => (b.type === "personalized_products" ? { ...b, title: "x" } : b));
    for (const cs of [heading, products])
      expect(contentProblem({ cs, sk: written })).toEqual({ kind: "subject", locale: "cs" });
    expect(contentProblem({ cs: starterContent() })).toEqual({ kind: "no_content" });
  });
});

describe("times of a campaign", () => {
  const [plan, start, end] = [
    "2026-12-01T08:00:00Z",
    "2026-12-01T08:01:00Z",
    "2026-12-01T09:00:00Z",
  ];
  const times = { scheduled_at: plan, started_at: start, finished_at: end };
  it("names each of them, and an end by cancelling is never called sent", () => {
    expect(campaignTimes({ status: "sent", ...times })).toEqual([
      { label: "scheduledAt", at: plan },
      { label: "startedAt", at: start },
      { label: "finishedAt", at: end },
    ]);
    expect(campaignTimes({ status: "cancelled", scheduled_at: plan, finished_at: end })).toEqual([
      { label: "scheduledAt", at: plan },
      { label: "cancelledAt", at: end },
    ]);
    expect(campaignTimes({ status: "draft" })).toEqual([]);
  });
});

describe("results of a campaign", () => {
  const stats = { sent: 0, accepted: 0, failed: 0, uncertain: 0 };
  it("a number is shown once it was measured, a zero included", () => {
    expect(resultsKnown({ ...stats, sent: 10 })).toBe(false);
    expect(resultsKnown({ ...stats, sent: 10, accepted: 1 })).toBe(true);
    expect(resultsKnown({ ...stats, sent: 10, failed: 10 })).toBe(true);
    expect(resultsKnown(stats)).toBe(true);
  });
  it("a campaign is still sending until the last email in the queue is settled", () => {
    const all = { ...stats, recipients: 44, skipped: 0, clicked: 0, clicks: 0 };
    const of = (status: "sending" | "sent", counts: Partial<typeof all>) =>
      stillSending({
        status,
        stats: { ...all, unsubscribed: 0, bounced: 0, complained: 0, ...counts },
      });
    expect(of("sending", { sent: 20, accepted: 20 })).toBe(true);
    expect(of("sent", { sent: 44, accepted: 20, failed: 2 })).toBe(true);
    expect(of("sent", { sent: 44, accepted: 41, failed: 2, uncertain: 1 })).toBe(false);
  });
});

describe("email preview", () => {
  it("loads the shop's pictures from the bucket and leaves other addresses alone", () => {
    const html =
      '<a href="http://shop.test/media/x"><img alt="a" src="http://shop.test/media/t/1.jpg" /></a><img src="https://other.test/logo.png">';
    expect(withBucketPictures("http://s3.test/public/", html)).toBe(
      '<a href="http://shop.test/media/x"><img alt="a" src="http://s3.test/public/media/t/1.jpg" /></a><img src="https://other.test/logo.png">',
    );
  });
});

describe("a preview of what is written so far", () => {
  const heading = { type: "heading", text: "Zima" } as const;
  const bare = { type: "heading", text: " " } as const;

  it("takes the finished blocks and names the rest by their place", () => {
    const { content, missing } = finishedContent({
      subject: " ",
      preheader: " Teplo ",
      blocks: [bare, heading, { type: "button", label: "", href: "/" }],
    });
    expect(content).toEqual({ subject: "", preheader: "Teplo", blocks: [heading] });
    expect(missing).toEqual(["subject", { n: 1, type: "heading" }, { n: 3, type: "button" }]);
  });

  it("misses nothing once all is written", () => {
    const written = { subject: "Zima", preheader: "", blocks: [heading] };
    expect(finishedContent(written)).toEqual({ content: written, missing: [] });
  });
});
