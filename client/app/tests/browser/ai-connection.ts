import { t } from "@situate/localization";
import { expect, type Page } from "./test";

export async function addOpenAiConnection(page: Page) {
  const connections = page.getByRole("region", {
    name: "Connections",
    exact: true,
  });
  await connections.getByRole("button", { name: "Add connection" }).click();
  await page
    .locator(".ai-provider-grid")
    .getByRole("button", { name: "OpenAI", exact: true })
    .click();
  await page
    .locator(".ai-choices button")
    .filter({ has: page.getByText(t("ai.apiKeyMethod"), { exact: true }) })
    .click();
  await page.locator("input[id^=ai-key--]").fill("synthetic-test-key");
  await page
    .getByRole("button", { name: t("ai.saveAIAccess"), exact: true })
    .click();
  await expect(
    connections.getByText("Selected for this workspace", { exact: true }),
  ).toBeVisible();
}
