import { expect, test } from "vitest";
import { create } from "./formats";
import { protocolCall } from "./transport";

test("format services send plain documents through the formats protocol", async () => {
  const requests: Record<string, unknown>[] = [];
  const root = { name: "prop", namespace: "DAV:", children: ["Notes"] };
  const calendar = {
    name: "VCALENDAR",
    properties: [{ name: "VERSION", value: "2.0" }],
  };
  const card = {
    name: "VCARD",
    properties: [{ name: "VERSION", value: "4.0" }],
  };
  const results = [root, "xml", calendar, "ics", card, "vcf"];
  const context = create(
    protocolCall("formats", async <T>(request: Record<string, unknown>) => {
      requests.push(request);
      return results.shift() as T;
    }),
  );
  expect(await context.xml.stringify(await context.xml.parse("xml"))).toBe(
    "xml",
  );
  expect(
    await context.icalendar.stringify(await context.icalendar.parse("ics")),
  ).toBe("ics");
  expect(await context.vcard.stringify(await context.vcard.parse("vcf"))).toBe(
    "vcf",
  );
  expect(requests).toEqual(
    [
      { action: "xml.parse", input: { source: "xml" } },
      { action: "xml.stringify", input: { root } },
      { action: "icalendar.parse", input: { source: "ics" } },
      { action: "icalendar.stringify", input: { document: calendar } },
      { action: "vcard.parse", input: { source: "vcf" } },
      { action: "vcard.stringify", input: { document: card } },
    ].map((request) => ({
      operation: "protocol",
      protocol: "formats",
      request,
    })),
  );
});

test("invalid data rejects without substituting an empty document", async () => {
  const context = create(() =>
    Promise.reject(new Error("native.plugins.formatInvalid")),
  );
  await expect(context.xml.parse("<broken")).rejects.toThrow(
    "native.plugins.formatInvalid",
  );
});
