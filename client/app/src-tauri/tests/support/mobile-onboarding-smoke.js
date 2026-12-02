window.mobileOnboardingSmoke = (() => {
  const { invoke, wait } = window.nativeSmokeWait;
  const query = (selector) => document.querySelector(selector);
  const snapshot = () => invoke("workspace_snapshot");
  const visible = (element) =>
    element?.getClientRects().length &&
    getComputedStyle(element).visibility === "visible" &&
    !element.closest("[inert], [aria-hidden='true']");
  const editable = (element) =>
    visible(element) && !element.matches(":disabled, [readonly]") && element;
  const button = (label) =>
    [...document.querySelectorAll("button")].find((element) => {
      if (!editable(element)) return false;
      const text = (element.querySelector("strong") ?? element).cloneNode(true);
      text
        .querySelectorAll('[aria-hidden="true"]')
        .forEach((node) => node.remove());
      return text.textContent.trim() === label;
    });
  const click = async (label) =>
    (await wait(() => button(label), label)).click();
  const fill = async (selector, value) => {
    const field = await wait(() => editable(query(selector)), selector);
    field.focus();
    field.value = value;
    field.dispatchEvent(new Event("input", { bubbles: true }));
    field.blur();
  };
  const assert = (condition, message) => {
    if (!condition) throw new Error(message);
  };
  const progress = async (scope) =>
    (await invoke("onboarding_load", { scope })).record;
  const currentWorkspace = (name) =>
    wait(async () => {
      const state = await snapshot();
      return state.ready && state.current?.name === name && state.current;
    }, "onboarding-workspace");

  const entered = async (name) => {
    const { id: scope } = await currentWorkspace(name);
    await wait(async () => {
      const state = await snapshot();
      return visible(query(".topic-window")) && !state.onboarding;
    }, "onboarding-entered");
    const record = await progress(scope);
    assert(
      scope.startsWith("ios-documents:") &&
        record?.step === "complete" &&
        record.entered &&
        !record.paused &&
        record.fresh &&
        record.conversationId &&
        record.instructionRevision,
      "onboarding-not-retained",
    );
    assert(
      !query(".setup-frame, .setup-continuation, .setup-finale-overlay"),
      "onboarding-guidance-replayed",
    );
    const instructions = await invoke("files_request", {
      request: {
        workspaceId: scope,
        operation: "read",
        path: ".situate/working-method.md",
      },
    });
    assert(
      instructions.status === "ok" &&
        instructions.document.version.revision === record.instructionRevision &&
        instructions.document.version.text.includes(
          "Review tasks each Friday.",
        ),
      "onboarding-working-method-not-retained",
    );
    const access = await invoke("ai_status", { scope });
    assert(
      access.available &&
        access.config?.provider === "openai" &&
        access.selectedModel,
      "onboarding-connection-not-retained",
    );
    return record.conversationId;
  };

  const exercise = async (info, stage) => {
    stage("onboarding-create");
    await click("Create a workspace");
    await wait(() => {
      const skip = query(".unfolding-place button.skip");
      if (editable(skip)) skip.click();
      return query("#workspace-parent")?.value;
    }, "onboarding-default-location");
    await fill("#workspace-name", info.onboardingWorkspace);
    await click("Create workspace");
    const { id: scope } = await currentWorkspace(info.onboardingWorkspace);
    assert(
      (await progress(scope))?.step === "access" && !query(".topic-window"),
      "onboarding-access-not-required",
    );

    stage("onboarding-connect");
    await click("OpenAI");
    await click("API key");
    await fill('input[id^="ai-key--"]', info.onboardingToken);
    await click("Save AI access");
    stage("onboarding-check");
    await click("Check and continue");

    const fresh = await wait(
      () => editable(query('input[id$="-fresh"]')),
      "onboarding-access-check-completed",
    );
    stage("onboarding-method");
    fresh.click();
    assert(fresh.checked, "onboarding-start-fresh");
    await fill(
      'textarea[id$="-preferences"]',
      "[e2e:onboarding-method] Review tasks each Friday.",
    );
    await click("Start setting up my workspace");
    stage("onboarding-confirm");
    await click("Adopt working method");

    stage("onboarding-finish");
    await click("Finish setup");
    await wait(() => {
      const finale = button("Go to workspace");
      if (finale) finale.click();
      return visible(query(".topic-window")) && !query(".setup-finale-overlay");
    }, "onboarding-finale");
    const conversation = await entered(info.onboardingWorkspace);
    await wait(async () => {
      const setup = await invoke("ai_conversation_snapshot", {
        scope,
        conversation,
      });
      return !setup.taskActive && !setup.questionBusy;
    }, "onboarding-conversation-settled");
    return scope;
  };
  return { exercise, entered };
})();
