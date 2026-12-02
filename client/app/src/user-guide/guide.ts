import type { ViewTarget } from "../layout/navigation";

export type GuideTarget = { article?: string; section?: string };
type GuideText = {
  title: string;
  summary: string;
  html: string;
  sections: { id: string; title: string }[];
  lang: "en" | "de";
};
export type GuideArticle = GuideText & {
  id: string;
  translations?: { de?: GuideText };
};
export type GuideCatalog = {
  articles: GuideArticle[];
  featured: string[];
  chapters: {
    id: string;
    title: string;
    groups: { id: string; title: string; articles: string[] }[];
  }[];
};

export const guideViewId = "user-guide";
export const hasConnectionGuide =
  import.meta.env.SITUATE_GUIDE_CONNECTION_HELP === true;

export function guideTarget({ article, section }: GuideTarget = {}): Extract<
  ViewTarget,
  { kind: "view" }
> {
  return article
    ? {
        kind: "view",
        viewId: guideViewId,
        contentId: section ? `${article}#${section}` : article,
      }
    : { kind: "view", viewId: guideViewId };
}

export const connectionGuideTarget = guideTarget({
  article: "connect-an-ai-provider",
  section: "connection-troubleshooting",
});

let catalog: Promise<GuideCatalog> | undefined;
export function loadGuide(): Promise<GuideCatalog> {
  catalog ??= fetch("/user-guide/content.json", { mode: "same-origin" })
    .then(async (response) => {
      if (!response.ok)
        throw new Error("Could not read the bundled user guide.");
      const data: GuideCatalog = await response.json();
      if (!data.articles.length)
        throw new Error("The bundled user guide is empty.");
      return data;
    })
    .catch((error: unknown) => {
      catalog = undefined;
      throw error;
    });
  return catalog;
}
