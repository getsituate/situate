import { mount, enableAutoUnmount } from "@vue/test-utils";
import { afterEach, expect, it } from "vitest";
import { t } from "@situate/localization";
import SetupProgress from "./SetupProgress.vue";
import { transitionFrame } from "./setup-transition";

enableAutoUnmount(afterEach);

it("labels the four first-day steps and keeps the compact label out of the accessibility tree", () => {
  const view = mount(SetupProgress, { props: { firstDay: true, step: 2 } });
  expect(view.findAll(".step-measure").map((label) => label.text())).toEqual([
    t("workspace.createAWorkspace"),
    t("onboarding.steps.access"),
    t("firstDay.steps.explanation"),
    t("firstDay.steps.about"),
  ]);
  expect(
    view.findAll(".step-text .sr-only").map((label) => label.text()),
  ).toEqual([
    "· " + t("onboarding.progress.done"),
    "· " + t("onboarding.progress.done"),
  ]);
  expect(view.get(".compact-step").attributes("aria-hidden")).toBe("true");
  expect(view.get(".compact-step").text()).toBe(
    t("firstDay.steps.explanation"),
  );
});

it("marks the examples complete before handing both current labels to About you", async () => {
  const view = mount(SetupProgress, {
    props: { firstDay: true, step: 2, transition: transitionFrame(900, 2, 3) },
  });
  expect(view.get("[aria-current=step] .step-text").text()).toContain(
    t("onboarding.progress.done"),
  );
  expect(view.find("[aria-current=step] .sparkles").exists()).toBe(true);
  expect(view.get(".compact-step").text()).toBe(
    t("firstDay.steps.explanation"),
  );
  await view.setProps({ step: 3, transition: transitionFrame(2500, 2, 3) });
  expect(view.findAll("[aria-current=step]")).toHaveLength(1);
  expect(view.get("[aria-current=step] .step-text").text()).toBe(
    t("firstDay.steps.about"),
  );
  expect(view.get(".compact-step").text()).toBe(t("firstDay.steps.about"));
  expect(view.findAll(".check")).toHaveLength(3);
  expect(view.find(".sparkles").exists()).toBe(false);
});

it("uses one centered compact label for the five-step conversation sequence", () => {
  const view = mount(SetupProgress, { props: { step: 4 } });
  expect(view.findAll("li")).toHaveLength(5);
  expect(view.get("[aria-current=step] .step-text").text()).toBe(
    t("onboarding.steps.support"),
  );
  expect(view.get(".compact-step").text()).toBe(t("onboarding.steps.support"));
  expect(view.get(".compact-step").attributes("aria-hidden")).toBe("true");
});
