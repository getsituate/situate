import "@situate/localization/onboarding";
import { t } from "@situate/localization";

export function firstDayExamples() {
  const note = {
    name: t("onboarding.firstDay.examples.note.name"),
    lines: [
      t("onboarding.firstDay.examples.note.guests"),
      t("onboarding.firstDay.examples.note.alex"),
      t("onboarding.firstDay.examples.note.sam"),
    ],
  };
  const tasks = {
    items: [
      t("onboarding.firstDay.examples.tasks.ingredients"),
      t("onboarding.firstDay.examples.tasks.drinks"),
    ],
    due: t("onboarding.firstDay.examples.tasks.due"),
  };
  const vegan = t("onboarding.firstDay.examples.recipes.vegan");
  const glutenFree = t("onboarding.firstDay.examples.recipes.glutenFree");

  return [
    {
      id: "note",
      intro: t("onboarding.firstDay.examples.note.intro"),
      title: t("onboarding.firstDay.examples.note.title"),
      request: t("onboarding.firstDay.examples.note.request"),
      result: note,
    },
    {
      id: "tasks",
      intro: t("onboarding.firstDay.examples.tasks.intro"),
      title: t("onboarding.firstDay.examples.tasks.title"),
      request: t("onboarding.firstDay.examples.tasks.request"),
      result: tasks,
    },
    {
      id: "shopping",
      intro: t("onboarding.firstDay.examples.shopping.intro"),
      title: t("onboarding.firstDay.examples.shopping.title"),
      request: t("onboarding.firstDay.examples.shopping.request"),
      result: {
        message: t("onboarding.firstDay.examples.shopping.result"),
        sources: [note.name, ...tasks.items],
      },
    },
    {
      id: "calendar",
      intro: t("onboarding.firstDay.examples.calendar.intro"),
      title: t("onboarding.firstDay.examples.calendar.title"),
      request: t("onboarding.firstDay.examples.calendar.request"),
      result: {
        message: t("onboarding.firstDay.examples.calendar.result"),
        source: t("onboarding.firstDay.examples.calendar.source"),
        requirement: t("onboarding.firstDay.examples.calendar.requirement"),
      },
    },
    {
      id: "recipes",
      intro: t("onboarding.firstDay.examples.recipes.intro"),
      title: t("onboarding.firstDay.examples.recipes.title"),
      request: t("onboarding.firstDay.examples.recipes.request"),
      result: {
        preview: t("onboarding.firstDay.examples.recipes.preview"),
        name: t("onboarding.firstDay.examples.recipes.name"),
        filters: [vegan, glutenFree],
        recipes: [
          {
            name: t("onboarding.firstDay.examples.recipes.pizza"),
            tags: [vegan],
          },
          {
            name: t("onboarding.firstDay.examples.recipes.dough"),
            tags: [glutenFree],
          },
          {
            name: t("onboarding.firstDay.examples.recipes.salad"),
            tags: [vegan, glutenFree],
          },
        ],
      },
    },
  ] as const;
}
