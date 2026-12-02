export type GuideArticle = {
  id: string;
  title: string;
  summary: string;
  html: string;
  sections: { id: string; title: string }[];
};

export type GuideTarget = {
  article?: string;
  section?: string;
};

type GuideCatalog = {
  externalLinks?: string[];
  articles: GuideArticle[];
  featured: string[];
  chapters: {
    id: string;
    title: string;
    groups: { id: string; title: string; articles: string[] }[];
  }[];
};

const fixtures = import.meta.glob<GuideCatalog>("./generated/manual.json", {
  eager: true,
  import: "default",
});
export const manual = fixtures["./generated/manual.json"] ?? {
  articles: [],
  featured: [],
  chapters: [],
};
export const guideById = new Map(
  manual.articles.map((article) => [article.id, article]),
);
