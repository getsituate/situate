import type { InjectionKey, Ref } from "vue";
import type { ViewTarget } from "../layout/navigation";
import { readSyncPilotPreference } from "../synchronization/pilot";
import appLinks from "./app-links.json";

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
export type GuideTopic = {
  id: string;
  title: string;
  translations?: { de?: string };
};
export type GuideCatalog = {
  articles: GuideArticle[];
  featured: string[];
  chapters: (GuideTopic & {
    groups: (GuideTopic & { articles: string[] })[];
  })[];
};

export const guideViewId = "user-guide";
export type GuideViewTarget = Extract<ViewTarget, { kind: "view" }> & {
  viewId: typeof guideViewId;
};
export type GuideLinkId = keyof typeof appLinks;
type GuideNavigation = (target: GuideViewTarget) => Promise<boolean>;
export const guideNavigationKey: InjectionKey<
  Ref<GuideNavigation | undefined>
> = Symbol("guideNavigation");

export function guideTarget({
  article,
  section,
}: GuideTarget = {}): GuideViewTarget {
  return article
    ? {
        kind: "view",
        viewId: guideViewId,
        contentId: section ? `${article}#${section}` : article,
      }
    : { kind: "view", viewId: guideViewId };
}

export function guideTargetFromHref(href: string): GuideViewTarget | undefined {
  const match = /^situate:\/\/guide\/([a-z][a-z\d-]*)$/.exec(href);
  return match ? guideTarget({ article: match[1] }) : undefined;
}

export function guideLinkTarget(link: GuideLinkId): GuideViewTarget {
  return guideTarget(appLinks[link]);
}

let catalog: Promise<GuideCatalog> | undefined;
export function loadGuide(): Promise<GuideCatalog> {
  catalog ??= fetch("/user-guide/content.json", { mode: "same-origin" })
    .then(async (response) => {
      if (!response.ok)
        throw new Error("Could not read the bundled user guide.");
      const data: GuideCatalog = await response.json();
      if (!data.articles.length)
        throw new Error("The bundled user guide is empty.");
      if ((await readSyncPilotPreference()) === null) {
        const sync = "synchronize-a-workspace";
        data.articles = data.articles.filter(({ id }) => id !== sync);
        data.featured = data.featured.filter((id) => id !== sync);
        for (const chapter of data.chapters)
          for (const group of chapter.groups)
            group.articles = group.articles.filter((id) => id !== sync);
      }
      return data;
    })
    .catch((error: unknown) => {
      catalog = undefined;
      throw error;
    });
  return catalog;
}
