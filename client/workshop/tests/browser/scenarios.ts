import { selectOption } from "./select";
import { expect, type Page } from "./test";
import { canonicalScenario, isScenario } from "../../src/workshop/simulation";
import {
  scenarioCatalog,
  scenarioForState,
} from "../../src/workshop/scenario-catalog";

export async function selectScenario(page: Page, id: string) {
  if (!isScenario(id)) throw new Error(`Unknown scenario state: ${id}`);
  const canonical = canonicalScenario(id);
  const scenario = scenarioForState(canonical);
  const list = page.getByRole("combobox", { name: "Scenario", exact: true });
  const states = page.getByLabel("Starting state", { exact: true });
  const listed = scenarioCatalog.includes(scenario);
  const currentState =
    !listed && (await states.count())
      ? await states.getAttribute("data-value")
      : null;
  const sameScenario = listed
    ? (await list.getAttribute("data-value")) === scenario.id
    : scenario.states.some((state) => state.id === currentState);
  if (!sameScenario) {
    if (!listed)
      throw new Error(`Open an unlisted scenario from its direct link: ${id}`);
    await selectOption(list, scenario.id);
  }
  if (scenario.states.length > 1) {
    if ((await states.getAttribute("data-value")) !== canonical)
      await selectOption(states, canonical);
    else if (sameScenario)
      await page
        .getByRole("button", { name: "Reset scenario", exact: true })
        .click();
  } else if (sameScenario)
    await page
      .getByRole("button", { name: "Reset scenario", exact: true })
      .click();
  await expect(page).toHaveURL(new RegExp(`[?&]scenario=${canonical}(?:&|$)`));
}
