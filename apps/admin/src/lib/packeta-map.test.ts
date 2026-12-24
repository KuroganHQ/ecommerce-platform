import { describe, expect, test } from "vitest";
import { mapUrl, pointMessage } from "./packeta-map.ts";

const point = {
  id: "4101",
  name: "Z-BOX Praha 1",
  street: "Dlouhá 1",
  city: "Praha",
  zip: "110 00",
  country: "CZ",
};

describe("the Packeta map", () => {
  const map = {} as Window;
  const said = (data: unknown, more = {}) =>
    pointMessage({ origin: "https://widget.packeta.com", source: map, data, ...more }, map, {
      origin: "https://widget.packeta.com",
    });
  const answer = {
    packetaWidgetMessage: true,
    packetaPoint: { ...point, id: 4101, country: "cz" },
  };

  test("opens at the address of the widget, without anything about the customer", () => {
    const url = mapUrl(
      { script_url: "https://widget.packeta.com/v6/www/js/library.js", api_key: "a b" },
      "CZ",
      "cs",
    );
    expect(url.href).toBe(
      "https://widget.packeta.com/v6/#/?apiKey=a+b&country=cz&language=cs&version=6",
    );
  });

  test("gives the chosen point, also as text", () => {
    expect(said(answer)).toEqual({ point });
    expect(said(JSON.stringify(answer))).toEqual({ point });
  });

  test("a chosen point that cannot be read is not taken for a closed map", () => {
    const { zip: _zip, ...partial } = answer.packetaPoint;
    expect(said({ ...answer, packetaPoint: partial })).toEqual({ point: null, unreadable: true });
    expect(said({ ...answer, packetaPoint: null })).toEqual({ point: null });
  });

  test("closed without a choice", () => {
    expect(said({ packetaWidgetMessage: true })).toEqual({ point: null });
  });

  test("other origins, other windows and other messages are ignored", () => {
    expect(said(answer, { origin: "https://evil.example" })).toBeUndefined();
    expect(said(answer, { source: {} as Window })).toBeUndefined();
    expect(said({ packetaPoint: answer.packetaPoint })).toBeUndefined();
    expect(said("not json")).toBeUndefined();
  });
});
