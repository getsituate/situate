import { inject, type InjectionKey } from "vue";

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

const connectionTarget = {
  article: "connect-an-ai-provider",
  section: "connection-troubleshooting",
};
export const openGuideKey = Symbol() as InjectionKey<
  (invoker: HTMLElement, target: GuideTarget) => void
>;

export function useUserGuide() {
  const open = inject(openGuideKey, undefined);
  const available = !!open;
  return {
    available,
    connectionHelp:
      available && import.meta.env.SITUATE_GUIDE_CONNECTION_HELP === true,
    show(event: MouseEvent, forConnection = false) {
      if (available && event.currentTarget instanceof HTMLElement)
        open(event.currentTarget, forConnection ? connectionTarget : {});
    },
  };
}
