import { expect, test } from "vitest";
import { pairingRequestId, syncName } from "./sync-names";

test("the same workspace or device has the same name on both sides", () => {
  expect(syncName("f73f286f-a4c5-4470-9c94-4aae1c3d77ff")).toBe(
    "Flora Jade Iris",
  );
  expect(syncName("F73F286FA4C544709C944AAE1C3D77FF")).toBe("Flora Jade Iris");
  expect(syncName(pairingRequestId(Array<number>(32).fill(12)))).toBe(
    "Aurora Poppy Sora",
  );
});

test("a list with two identical short names gives both an extra name", () => {
  const first = "237a3091-100a-4ebb-a2ca-0000000002bc";
  const second = "237a3091-100a-4ebb-a2ca-0000000008a0";
  expect(syncName(first, [first])).toBe("Pine Reed Alba");
  expect(syncName(first, [first, second])).toBe("Pine Reed Alba · Sierra Kai");
  expect(syncName(second, [second, first])).toBe("Pine Reed Alba · Nori Cedar");
});

test("even names with identical extra words remain distinct", () => {
  const first = "237a3091-100a-4ebb-a2ca-000000008b7a";
  const second = "237a3091-100a-4ebb-a2ca-000000018a68";
  expect(syncName(first, [first, second])).toBe(`Zora Kai Tala · ${first}`);
  expect(syncName(second, [first, second])).toBe(`Zora Kai Tala · ${second}`);
});
