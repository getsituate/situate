import { afterEach, expect, test, vi } from "vitest";
import { guideTarget, loadGuide, type GuideCatalog } from "./guide";

afterEach(() => vi.unstubAllGlobals());

test("uses distinct pane targets for the contents, an article, and a section", () => {
  expect(guideTarget()).toEqual({ kind: "view", viewId: "user-guide" });
  expect(guideTarget({ article: "organize-notes" })).toEqual({
    kind: "view",
    viewId: "user-guide",
    contentId: "organize-notes",
  });
  expect(
    guideTarget({ article: "organize-notes", section: "choose-a-folder" }),
  ).toEqual({
    kind: "view",
    viewId: "user-guide",
    contentId: "organize-notes#choose-a-folder",
  });
});

test("shares the local catalog request, retries failed reads, and reuses a successful read", async () => {
  let respond!: (response: Response) => void;
  const pending = new Promise<Response>((resolve) => {
    respond = resolve;
  });
  const catalog: GuideCatalog = {
    chapters: [
      {
        id: "setup",
        title: "Setup",
        groups: [{ id: "notes", title: "Notes", articles: ["organize-notes"] }],
      },
    ],
    featured: ["organize-notes"],
    articles: [
      {
        id: "organize-notes",
        title: "Organize notes",
        summary: "Choose a folder.",
        html: "<p>Open your workspace.</p>",
        sections: [],
        lang: "en",
      },
    ],
  };
  const request = vi
    .fn<typeof fetch>()
    .mockReturnValueOnce(pending)
    .mockResolvedValueOnce(Response.json({ ...catalog, articles: [] }))
    .mockResolvedValueOnce(Response.json(catalog));
  vi.stubGlobal("fetch", request);

  const first = loadGuide();
  expect(loadGuide()).toBe(first);
  expect(request).toHaveBeenCalledExactlyOnceWith("/user-guide/content.json", {
    mode: "same-origin",
  });
  respond(new Response(null, { status: 404 }));
  await expect(first).rejects.toThrow("Could not read the bundled user guide.");
  await expect(loadGuide()).rejects.toThrow("The bundled user guide is empty.");
  await expect(loadGuide()).resolves.toEqual(catalog);
  await expect(loadGuide()).resolves.toEqual(catalog);
  expect(request).toHaveBeenCalledTimes(3);
});
