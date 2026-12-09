import {
  upgradeNote,
  upgradeNoteAfter,
  upgradeNoteBefore,
  upgradeWorkspaceName,
} from "./upgrade-workspace-fixture.mjs";

const pendingNote = `${upgradeNoteAfter}\nUnsaved cancellation marker\n`;
export function upgradeWorkspaceJourney({
  actions,
  observe,
  verify,
  verifyCancellation,
  writable,
  legacyRestartFlow = false,
  appName = "Situate",
  progress = () => {},
}) {
  async function step(name, action) {
    progress(`${name}:started`);
    try {
      const result = await action();
      progress(`${name}:completed`);
      return result;
    } catch (error) {
      progress(`${name}:failed`);
      throw error;
    }
  }
  const window = `${upgradeWorkspaceName} — ${appName}`;
  const button = (name) => ({ role: "AXButton", name, window });
  const text = (name) => ({ role: "AXStaticText", name, window });
  const editor = { role: "AXTextArea", name: "Markdown source", window };
  const click = (target) => actions([{ assert: target }, { click: target }]);
  const navigate = (name) =>
    actions([
      { navigation: button(name) },
      { assert: button(name) },
      { click: button(name) },
    ]);
  const expect = (target, onPending) =>
    actions([{ assert: target }], onPending);
  const key = (key, modifiers = []) => actions([{ key: { key, modifiers } }]);
  const fill = async (type) => {
    await actions([{ focus: editor }]);
    await key("a", ["command"]);
    const lines = type.split("\n");
    // System Events drops newlines in typed strings; send Return to the editor.
    await actions(
      lines.flatMap((line, index) => [
        ...(index ? [{ key: { key: "return", modifiers: [] } }] : []),
        ...(line ? [{ type: line }] : []),
      ]),
    );
    await expect({ ...editor, value: type });
  };
  const openNote = async () => {
    await navigate("Files");
    await click(button(upgradeNote));
    await click({ role: "AXPopUpButton", name: "File actions", window });
    await click({ role: "AXMenuItem", name: "Edit source", window });
  };
  const restartConfirmation = text("Restart to update Situate?");
  const requestInstall = async (label) => {
    await click(button(label));
    if (legacyRestartFlow) {
      await expect(restartConfirmation);
      await click(button("Install and restart"));
      return;
    }
    let confirmed = false;
    return async () => {
      if (confirmed || !(await observe(restartConfirmation))) return;
      confirmed = true;
      await step("confirm_running_actions", () =>
        click(button("Stop actions and restart")),
      );
    };
  };
  return {
    open: () =>
      step("open_workspace", async () => {
        await click({
          role: "AXButton",
          name: "Open a workspace Choose an existing Situate workspace folder.",
        });
        await actions([{ openFolderPath: true }]);
        await actions([{ folderField: true }]);
        await actions([
          { type: "{{upgradeWorkspace}}" },
          { folderField: "{{upgradeWorkspace}}" },
        ]);
        await key("return");
        await click({ role: "AXButton", name: "Open" });
        await openNote();
        await expect({ ...editor, value: upgradeNoteBefore });
        await verify(upgradeNoteBefore);
      }),
    author: () =>
      step("save_predecessor_note", async () => {
        await fill(upgradeNoteAfter);
        await expect(text("Saved"));
        await verify(upgradeNoteAfter);
      }),
    async update() {
      await writable(false);
      try {
        await step("create_unsaved_draft", async () => {
          await actions([
            { focus: editor },
            { replaceText: { ...editor, value: pendingNote } },
          ]);
        });
        await step("dismiss_draft_save_error", async () => {
          await expect(text("Action could not be completed"));
          await click(button("Dismiss"));
        });
        await step("verify_unsaved_editor", async () => {
          await expect({ ...editor, value: pendingNote });
          await expect(text("Not saved"));
          await verify(upgradeNoteAfter);
        });
        await step("open_update", async () => {
          await click(button("Update available"));
          await expect(text("The update is verified and ready to install."));
        });
        const confirmRunning = await step("confirm_first_install", () =>
          requestInstall("Install and restart"),
        );
        await step("observe_unsaved_dialog", async () => {
          await expect(text("Keep your unsaved changes"), confirmRunning);
          await expect({
            ...editor,
            name: "Retained unsaved source",
            value: pendingNote,
          });
        });
        const cancel = button("Cancel");
        await step("find_cancel", () => expect(cancel));
        await step("press_cancel", () => actions([{ click: cancel }]));
        await step("verify_cancellation", async () => {
          if (!legacyRestartFlow) {
            await expect(text("Force update and restart?"));
            await click(button("Not now"));
          }
          await expect(button("Try installation again"));
          await verifyCancellation(pendingNote);
        });
      } finally {
        await writable(true);
      }
      return step("retry_install", () =>
        requestInstall("Try installation again"),
      );
    },
    reopen: (expectedNote = pendingNote) =>
      step("reopen_workspace", async () => {
        await step("reopen_conversation", async () => {
          await navigate("Archive follow-up");
          await expect(text("The field notes are ready to review."));
        });
        await step("reopen_plugin", async () => {
          await navigate("Plugins");
          await expect(text("Archive index"));
          await expect(button("Disable"));
        });
        await step("reopen_note", openNote);
        await step("verify_reopened_note", async () => {
          await expect({ ...editor, value: expectedNote });
          await verify(expectedNote);
        });
      }),
  };
}
