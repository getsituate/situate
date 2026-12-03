import { describe, expect, it } from "vitest";
import {
  fullReference,
  requestReference,
  shortReference,
} from "./pairing-references";

describe("pairing references", () => {
  it("extends only colliding suffixes until loaded entries differ", () => {
    const first = "f73f286f-a4c5-4470-9c94-4aae1c3d77ff";
    const second = "f73f286f-a4c5-4470-9c94-1aae1c3d77ff";
    const other = "4fc216a3-4fa2-4e20-b071-c52b5ca3c27b";
    const ids = [first, second, other];
    expect(shortReference(first, ids)).toBe("4aae 1c3d 77ff");
    expect(shortReference(second, ids)).toBe("1aae 1c3d 77ff");
    expect(shortReference(other, ids)).toBe("5ca3 c27b");
    expect(fullReference(first)).toBe(
      "f73f 286f a4c5 4470 9c94 4aae 1c3d 77ff",
    );
  });

  it("keeps leading zeroes in exact request IDs", () => {
    expect(requestReference([0, 3, 10, 255])).toBe("00030aff");
  });
});
