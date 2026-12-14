import { describe, expect, it } from "vitest";

import { featured } from "./landscape";

describe("the home page's headline panel", () => {
  it("offers only the persistent indices where the service marks them", () => {
    const views = [{ id: 2, pinned: true }, { id: 5, pinned: false }, { id: 3, pinned: true }, { id: 6 }];
    expect(featured(views).map((view) => view.id)).toEqual([2, 3]);
  });

  it("offers everything when nothing is marked persistent", () => {
    const views = [{ id: 1 }, { id: 2, pinned: false }];
    expect(featured(views)).toEqual(views);
    expect(featured([])).toEqual([]);
  });
});
