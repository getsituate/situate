# Plugin view SDK

## `host.ai`

AI calls from a view action or a service invocation. Both calls reject during checks and previews.

- `host.ai.startChat`

  ```text
  (prompt: string) => Promise<PluginChatStart>
  ```

  Create a regular chat, submit its first message and open it through ordinary navigation. This call does not accept a placement. `started` confirms submission, not delivery or completion. After an uncertain handoff, inspect the retained chat before retrying.

- `host.ai.prompt`

  ```text
  (prompt: string, options?: PluginPromptOptions) => Promise<string>
  ```

  Return completed text without opening a chat or adding workspace context or tools. Omit options for the default chat model. Invalid or unavailable overrides reject without changing settings.

## `host.chat`

Open regular chat drafts from a user action in a view. Unavailable in checks and previews.

- `host.chat.openDraft`

  ```text
  (options: PluginChatDraftOptions) => Promise<PluginChatDraft>
  ```

  Open an empty chat composer with removable, previewable text attachments and optional placement. Sending is up to the user. If placement fails, reopen the retained draft by conversationId rather than creating a duplicate. See the `service-host` guide for limits and examples.

- `host.themeApi`

  ```text
  1 | undefined
  ```

  Version of the workspace theme contract, when available.

- `host.themeVariables`

  ```text
  readonly string[] | undefined
  ```

  Names of CSS variables supported by the current workspace theme contract, when available.

## `host.localization`

Localize built-in interface messages and errors.

- `host.localization.text`

  ```text
  (key: import("@situate/localization").MessageKey, params?: import("@situate/localization").Parameters) => string
  ```

  Translate a message key.

- `host.localization.error`

  ```text
  (error: unknown) => string
  ```

  Translate a host error for display.

## `host.vue`

Vue primitives backed by the application's Vue runtime.

- `host.vue.defineComponent`: Define a Vue component.
- `host.vue.h`: Create a Vue virtual node.
- `host.vue.ref`: Create a reactive value.
- `host.vue.useId`: Create a component-scoped ID.
- `host.vue.shallowRef`: Track replacement of a value without converting its contents.
- `host.vue.reactive`: Create a reactive object.
- `host.vue.computed`: Derive a reactive value.
- `host.vue.readonly`: Expose a read-only reactive value.
- `host.vue.watch`: Run a callback when a reactive source changes.
- `host.vue.watchEffect`: Track reactive reads and rerun their effect.
- `host.vue.onMounted`: Register a callback after mounting the component.
- `host.vue.onUnmounted`: Register cleanup after unmounting the component.
- `host.vue.onBeforeUnmount`: Register cleanup before unmounting the component.
- `host.vue.nextTick`: Wait for the next Vue update.
- `host.vue.compile`: Compile a template using the supplied Vue runtime.

## `host.ui`

Situate components. See `read_plugin_design` with resource `components` for their props, events and slots.

- `host.ui.SituateErrorDialog`: Show a failed action without replacing a usable view.
- `host.ui.SituateButton`: Labeled action.
- `host.ui.SituateIconButton`: Compact action with an accessible label.
- `host.ui.SituateIcon`: Decorative icon from the host vocabulary.
- `host.ui.SituateInput`: Single-line text, search or numeric input.
- `host.ui.SituateTextarea`: Multiline editable text.
- `host.ui.SituateCheckbox`: Boolean choice.
- `host.ui.SituateRadio`: One choice within a mutually exclusive group.
- `host.ui.SituateSelect`: Single-value choice with host listbox or mobile sheet.
- `host.ui.SituateSwitch`: Immediately applied boolean setting.
- `host.ui.SituateFilterChip`: Removable active filter.
- `host.ui.SituateField`: Control label, help and validation association.
- `host.ui.SituateBadge`: Short status or metadata.
- `host.ui.SituateNotice`: Contextual feedback or error.
- `host.ui.SituateEmptyState`: Empty collection or no matching results.
- `host.ui.SituatePanel`: Neutral content surface.
- `host.ui.SituateDialog`: Native modal dialog.
- `host.ui.SituateDialogActions`: Wrapping, end-aligned dialog action group.
- `host.ui.SituatePopover`: Anchored supplementary content.
- `host.ui.SituateMenu`: Anchored or pointer-positioned actions.
- `host.ui.SituateDisclosure`: Expandable supporting content.
- `host.ui.SituateTooltip`: Supplementary hover/focus help.
- `host.ui.SituateInfoButton`: A compact info button that opens a short explanation.
- `host.ui.SituateProgress`: Measured or indeterminate progress.
- `host.ui.SituateScrollbars`: Host-wide indicators for native scrolling.
- `host.ui.SituateResizeHandle`: Caller-owned internal region resizing in pixels.

## `host.navigation`

Navigate to semantic destinations in the current workspace.

- `host.navigation.open`

  ```text
  (target: ViewTarget, ticket?: NavigationTicket, guard?: NavigationGuard, presentation?: PresentationValue) => Promise<boolean>
  ```

  Open a view or show an existing chat.

- `host.navigation.reveal`

  ```text
  (viewId: string, contentId: string, revision?: string, guard?: NavigationGuard) => Promise<boolean>
  ```

  Resolve and open a content item in a registered view.

## `host.layout`

Change the current workspace layout from a user action. A successful result can supply an opaque pane handle.

- `host.layout.createTab`

  ```text
  () => Promise<PluginLayoutResult>
  ```

  Create and select a workspace tab.

- `host.layout.switchTab`

  ```text
  (direction: "next" | "previous") => Promise<PluginLayoutResult>
  ```

  Select the next or previous workspace tab.

- `host.layout.splitPane`

  ```text
  (edge: PaneEdge) => Promise<PluginLayoutResult>
  ```

  Create a pane at the selected edge of the focused pane.

- `host.layout.focusPane`

  ```text
  (direction: PaneEdge) => Promise<PluginLayoutResult>
  ```

  Focus an adjacent pane in the selected direction.

- `host.layout.openInPane`

  ```text
  (pane: PluginPaneTarget, target: View) => Promise<boolean>
  ```

  Open a registered view in a pane returned by an earlier call. An invalid or expired handle returns false.

## `host.actions`

Invoke plugin actions and read their effective keyboard shortcuts.

- `host.actions.shortcut`

  ```text
  (id: string) => ShortcutHint | undefined
  ```

  Read the current shortcut for an action ID.

- `host.actions.run`

  ```text
  (id: string) => Promise<boolean>
  ```

  Run a registered action by ID.

- `host.actions.bind`

  ```text
  (id: string) => { shortcut: ShortcutHint | undefined; onClick: () => Promise<boolean>; }
  ```

  Provide the onClick and shortcut props for a shared button.

## `host.service`

Call this plugin's service exports.

- `host.service.invoke`

  ```text
  (exportName: string, args: unknown) => Promise<unknown>
  ```

  Invoke an explicitly declared service export.

## `host.dependencies`

Call or render public contributions from declared dependencies.

- `host.dependencies.invoke`

  ```text
  (pluginId: string, exportName: string, args: unknown) => Promise<unknown>
  ```

  Invoke a required plugin's declared service export. On failure, inspect error.dependencyChain for the called exports and their declared codes. Never repeat a write if error.outcome is unknown or missing.

- `host.dependencies.component`

  ```text
  (pluginId: string, name: string) => Vue.Component
  ```

  Get a required plugin's declared Vue component in the view realm.

## Request and result types

```text
interface PluginChatStart {
  conversationId: string;
  started: boolean;
  opened: boolean;
  error?: string;
}

interface PluginPromptOptions {
  model?: string;
  connectionId?: string;
}

interface PluginChatDraftOptions {
  attachments: { label: string; text: string }[];
  placement?: ChatPlacement;
}

interface PluginChatDraft {
  conversationId: string;
  opened: boolean;
  destination?: PaneAddress;
  placementError?: ChatPlacementError | "unconfirmed";
}

type ViewTarget =
  | { readonly kind: "empty" }
  | { readonly kind: "conversation"; readonly conversationId: string }
  | { readonly kind: "new-conversation"; readonly conversationId: string }
  | {
      readonly kind: "view";
      readonly viewId: string;
      readonly contentId?: string;
      readonly revision?: string;
    };

interface NavigationTicket {
  readonly workspaceId: string;
  readonly address: PaneAddress | null;
  readonly generation: number;
  readonly paneGeneration: number;
}

interface NavigationGuard {
  readonly signal?: AbortSignal;
  readonly isCurrent?: () => boolean;
}

type PresentationValue =
  | null
  | boolean
  | number
  | string
  | readonly PresentationValue[]
  | { readonly [key: string]: PresentationValue };

type PluginLayoutResult =
  | { readonly status: "applied"; readonly pane: PluginPaneTarget }
  | Exclude<LayoutActionResult, { status: "applied" }>;

type PaneEdge = "left" | "right" | "top" | "bottom";

type PluginPaneTarget = { readonly [paneTarget]: true };

type View = Extract<ViewTarget, { kind: "view" }>;

interface ShortcutHint {
  readonly keys: string;
  readonly label: string;
}

type ChatPlacement =
  | { kind: "current_pane" }
  | ({ kind: "existing_pane" } & PaneAddress)
  | {
      kind: "new_pane";
      edge: PaneEdge;
      tabId?: string;
      anchorPaneId?: string;
    }
  | { kind: "new_tab" };

interface PaneAddress {
  readonly tabId: string;
  readonly paneId: string;
}

type ChatPlacementError =
  | "target_unavailable"
  | "unavailable"
  | "cancelled"
  | "tab_limit"
  | "pane_limit";

type LayoutActionResult =
  | { readonly status: "applied"; readonly destination: NavigationTicket }
  | { readonly status: "limit"; readonly limit: "tabs" | "panes" }
  | { readonly status: "unchanged" | "cancelled" | "unavailable" };
```
