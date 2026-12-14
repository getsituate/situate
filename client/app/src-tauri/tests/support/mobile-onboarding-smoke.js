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

  const checkEntry = async (scope) => {
    await wait(async () => {
      const state = await snapshot();
      return visible(query(".topic-window")) && !state.onboarding;
    }, "onboarding-entered");
    assert(
      !query(".setup-frame, .setup-continuation, .setup-finale-overlay"),
      "onboarding-guidance-replayed",
    );
    const access = await invoke("ai_status", { scope });
    assert(
      access.available &&
        access.config?.provider === "openai" &&
        access.selectedModel,
      "onboarding-connection-not-retained",
    );
  };

  const entered = async (name) => {
    const { id: scope } = await currentWorkspace(name);
    await checkEntry(scope);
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
    return record.conversationId;
  };

  const context = "I review project notes on Fridays.";
  const firstDay = (scope) => invoke("first_day_load", { scope });
  const about = 'textarea[id$="-context"]';

  const connect = async (info, stage) => {
    await stage("onboarding-connect");
    await click("OpenAI");
    await click("API key");
    await fill('input[id^="ai-key--"]', info.onboardingToken);
    await click("Save AI access");
    await stage("onboarding-check");
    await click("Check and continue");
  };

  const firstChat = async (info) => {
    const { id: scope } = await currentWorkspace(info.onboardingWorkspace);
    await checkEntry(scope);
    if (info.phase === "guided") {
      const newChat = await wait(
        () => editable(query(".view-chooser .new-conversation")),
        "onboarding-unsent-chat-replayed",
      );
      newChat.click();
    }
    await wait(
      () =>
        visible(query(".first-steps")) &&
        editable(query(".chat-composer textarea")) &&
        editable(query('[data-first-step="workingMethod"]')) &&
        editable(query('[data-first-step="notes"]')),
      "onboarding-first-steps",
    );
    const conversations = await invoke("ai_conversations", { scope });
    assert(conversations.length === 0, "onboarding-unexpected-chats");
    const { record } = await firstDay(scope);
    assert(
      record?.stage === "complete" &&
        record.showSuggestions &&
        !Object.keys(record.started).length &&
        (await progress(scope))?.step === "complete",
      "onboarding-first-day-not-retained",
    );
    const { workspaceContextPath } = await snapshot();
    const path = await invoke("workspace_context_document", { scope });
    const reply = await invoke("files_request", {
      request: { workspaceId: scope, operation: "read", path },
    });
    assert(
      path === workspaceContextPath &&
        path.startsWith(".situate-context-") &&
        reply.status === "ok" &&
        reply.document.version.text === context,
      "onboarding-workspace-context-not-retained",
    );
  };

  const exercise = async (info, stage) => {
    if (info.phase === "guided") {
      await stage("onboarding-reopen");
      await firstChat(info);
      await stage("onboarding-working-method");
      query('[data-first-step="workingMethod"]').click();
      await click("Show me");
      await wait(
        () =>
          visible(query("[data-working-method-document]")) &&
          query(".workspace-document-body")?.textContent.includes(context),
        "onboarding-workspace-context",
      );
      await stage("onboarding-draft");
      await click("Open chat draft");
      await wait(
        () =>
          editable(query(".chat-composer textarea"))?.value?.startsWith(
            "Help me define a working method",
          ),
        "onboarding-unsent-draft",
      );
      return guided(info, stage);
    }
    const draft = info.onboardingWorkspace + " draft";
    if (info.phase === "onboarding") {
      await stage("onboarding-create");
      await click("Create a workspace");
      await wait(
        () => query("#workspace-parent")?.value,
        "onboarding-default-location",
      );
      assert(!query(".unfolding-place, .frame-art"), "onboarding-intro");
      await fill("#workspace-name", draft);
      await click("Create workspace");
    }
    await stage("onboarding-access");
    let { id: scope } = await currentWorkspace(
      info.phase === "onboarding" ? draft : info.onboardingWorkspace,
    );
    const workspace = await snapshot();
    const saved = await firstDay(scope);
    assert(
      scope.startsWith("ios-documents:") &&
        workspace.onboarding &&
        workspace.onboardingFlow === "firstDay" &&
        saved.record?.stage === "access" &&
        !saved.verified &&
        !query(".topic-window"),
      "onboarding-access-not-required",
    );
    await wait(
      () => visible(query(".setup-access-panel")),
      "onboarding-access-visible",
    );
    assert(
      !query(".unfolding-place, .setup-finale-overlay"),
      "onboarding-intro-replayed",
    );
    let rejection;
    try {
      await invoke("first_day_update", {
        scope,
        expectedRevision: saved.revision,
        action: { type: "verified" },
      });
    } catch (error) {
      rejection = String(error);
    }
    assert(rejection === "onboarding.modelCheckFailed", "unverified-access");

    if (info.phase === "resume") {
      await stage("onboarding-resume");
      await click("Check and continue");
      const field = await wait(() => editable(query(about)), "about-resumed");
      assert(field.value === context, "onboarding-context-lost");
      await click("Finish setup");
      await stage("onboarding-chat");
      await firstChat(info);
      return scope;
    }

    await connect(info, stage);
    await stage("onboarding-overview");
    await wait(
      () =>
        query(".setup-steps .active")?.textContent.includes(
          "How Situate works",
        ) && query(".example-request")?.textContent.includes("Six friends"),
      "onboarding-note",
    );
    await stage("onboarding-back");
    await click("Back");
    await wait(
      () => visible(query(".setup-access-panel")),
      "onboarding-return-access",
    );
    await click("Back");
    await wait(
      () => editable(query("#workspace-name"))?.value === draft,
      "onboarding-edit-name",
    );
    await stage("onboarding-edit");
    await fill("#workspace-name", info.onboardingWorkspace);
    await click("Continue");
    await stage("onboarding-move");
    const moved = await currentWorkspace(info.onboardingWorkspace);
    assert(
      moved.id !== scope &&
        !(await snapshot()).known.some((item) => item.id === scope),
      "onboarding-duplicate",
    );
    await stage("onboarding-return");
    scope = moved.id;
    assert((await firstDay(scope)).verified, "onboarding-check-lost");
    await wait(
      () => visible(query(".setup-access-panel")),
      "onboarding-updated-access",
    );
    await click("Continue");
    await wait(
      () => query(".example-request")?.textContent.includes("Six friends"),
      "onboarding-return-note",
    );
    await click("Continue");
    await wait(
      () => query(".example-request")?.textContent.includes("two tasks"),
      "onboarding-tasks",
    );
    await click("Continue");
    await wait(
      () => query(".example-request")?.textContent.includes("What’s left"),
      "onboarding-shopping",
    );
    await click("Result");
    await wait(
      () =>
        visible(query(".example-sources")) &&
        query(".example-sources").textContent.includes("Pizza night") &&
        query(".example-sources").textContent.includes("Pick up drinks"),
      "onboarding-note-and-task",
    );
    await click("Continue");
    await wait(
      () => query(".example-request")?.textContent.includes("an hour"),
      "onboarding-calendar",
    );
    await click("Continue");
    await wait(
      () =>
        query(".example-request")?.textContent.includes("recipe collection"),
      "onboarding-plugins",
    );
    await click("Continue");
    await stage("onboarding-about");
    await fill(about, context);
    assert(
      query(".setup-steps .active")?.textContent.includes("About you"),
      "onboarding-about-step",
    );
    await wait(async () => {
      const current = await firstDay(scope);
      return (
        current.verified &&
        current.record?.stage === "about" &&
        current.record.context === context
      );
    }, "onboarding-context-saved");
    return scope;
  };

  const guided = async (info, stage) => {
    await stage("onboarding-guided");
    const parent = await invoke("smoke_parent");
    await invoke("smoke_create_fixture", {
      parent: parent.id,
      name: info.guidedWorkspace,
    });
    const { id: scope } = await currentWorkspace(info.guidedWorkspace);
    const workspace = await snapshot();
    assert(
      workspace.onboarding &&
        !workspace.onboardingFlow &&
        (await progress(scope))?.step === "access",
      "onboarding-guided-not-required",
    );
    await connect(info, stage);
    const fresh = await wait(
      () => editable(query('input[id$="-fresh"]')),
      "onboarding-access-check-completed",
    );
    await stage("onboarding-method");
    fresh.click();
    assert(fresh.checked, "onboarding-start-fresh");
    await fill(
      'textarea[id$="-preferences"]',
      "[e2e:onboarding-method] Review tasks each Friday.",
    );
    await click("Start setting up my workspace");
    await stage("onboarding-confirm");
    await click("Adopt working method");

    await stage("onboarding-finish");
    await click("Finish setup");
    await wait(() => {
      const finale = button("Go to workspace");
      if (finale) finale.click();
      return visible(query(".topic-window")) && !query(".setup-finale-overlay");
    }, "onboarding-finale");
    const conversation = await entered(info.guidedWorkspace);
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
