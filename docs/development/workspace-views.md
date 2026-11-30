# Workspace views and navigation

The client host API lives in `client/app/src/layout/registry.ts`. `workspaceUi(workspaceId)` in `layout/runtime.ts` provides the workspace's registry, coordinator and presentation session. Native workspace authorization remains independent of these frontend objects.

## Registration

Register built-ins with `registry.register(definition)` and plugin views with `registry.registerPlugin({ pluginId, enabled, views })`. Definitions have `id`, `title()`, `icon`, a Vue `component`, and an optional `reveal(contentId, revision?)` callback returning JSON presentation state, synchronously or asynchronously. An optional synchronous `availability(target)` callback reads cached domain state and returns `{ status: "ready" | "loading" | "missing" | "unavailable" }` or `{ status: "error", error, retry? }`. It must not perform I/O or mutate navigation; `retry`, when supplied, returns a promise for an explicit retry. Plugin view IDs must begin with `${pluginId}:`; IDs cannot collide. Registration returns a disposer. Disabling a plugin must dispose its registration or call `removePlugin(pluginId)`.

Plugin registration requires successful application startup initialization through `initializeRecovery()` in `app/src/recovery.ts`. Before initialization and on initialization failure, every registry rejects plugin registration. During recovery, a workspace-bound registry admits only plugins individually resumed in that workspace; resume-all releases the temporary application-wide gate without changing saved enabled preferences. Use `createViewRegistry(workspaceId)` for workspace-owned registrations. Native resumption state is loaded before mounting the interface and updated through application events; see [plugin-free startup](../../client/README.md#plugin-free-startup-on-macos). Clearing a registry's local recovery flag cannot override application suspension.

A registry's local recovery mode removes registered plugin views and rejects further plugin registrations. Leaving local recovery does not automatically register them again. Removing a registration alone does not delete its saved navigation targets or histories. An installed plugin without a registered view remains unavailable; disabling or suspending it is not evidence that its content was deleted. Targets without an installed owner, or with content reported as missing, show the existing new-tab chooser, including conversations referenced by a restored layout. Loading, read failures and suspended plugins retain their loading, error or recovery states rather than being treated as deleted content. Uninstallation and confirmed plugin-directory removal are different: the host clears obsolete plugin targets, pins and presentation from open and closed pane histories. A replacement installation with the same plugin ID does not inherit the removed installation's presentation.

For example, a synthetic plugin can register a counter view against a supplied workspace registry:

```ts
import { defineComponent, h } from "vue";
import type { ViewRegistry } from "./layout/registry";

export function registerDemo(registry: ViewRegistry) {
  return registry.registerPlugin({
    pluginId: "demo",
    enabled: true,
    views: [
      {
        id: "demo:counter",
        title: () => "Demo counter",
        icon: "folder",
        component: defineComponent({
          props: { presentation: Object },
          emits: ["presentation"],
          setup(props, { emit }) {
            return () =>
              h(
                "button",
                {
                  onClick: () =>
                    emit("presentation", {
                      count: (props.presentation?.count ?? 0) + 1,
                    }),
                },
                String(props.presentation?.count ?? 0),
              );
          },
        }),
      },
    ],
  });
}
```

The example assumes a module under `client/app/src/`. Production view titles and visible strings belong in localization catalogs. The [workspace plugin runtime](../../client/README.md#plugin-runtime) supplies authorized registrations, enabled status and recovery checks for package entries. An entry factory returns view definitions rather than accessing the registry directly. Registration alone neither discovers nor executes plugin packages.

## Navigation and lifecycle

- `coordinator.open(target, ticket?, guard?, presentation?)` opens a registered view or conversation. Optional initial presentation is applied before mounting the destination. Targets are `{ kind: "view", viewId, contentId?, revision? }`, `{ kind: "conversation", conversationId }`, or `{ kind: "empty" }`. File content IDs are portable workspace-relative paths, not absolute paths or traversal paths. A revision requires a content ID.
- Settings and Plugins are workspace views. Their sidebar shortcuts open in the focused pane, and both views are available from the empty-pane chooser. Settings categories are presentation state within a history entry. The update notice can also open updates when no workspace layout is available; plugin-free startup does not depend on the layout.
- Ordinary opening uses the focused pane. Opening Files without a content ID restores that pane's most recent Files target and presentation, even after its original navigation entry was trimmed. A fresh pane starts without a selected file or expanded folders. Explicit file targets and back/forward navigation retain their own per-entry presentation. Conversation opening instead reveals an existing current display when present. Opening from an empty layout creates its first tab and pane; callers do not need to create tabs or split panes first.
- `session.capture({ tabId, paneId })` captures an explicit destination for deferred `open` calls. Focus changes do not retarget that ticket. Closing and reopening its pane or tab invalidates it, even when saved IDs are reused.
- `coordinator.reveal(viewId, contentId, revision?, guard?)` captures the focused pane before calling the view's optional resolver, then opens the target and retains the returned presentation. The resolver must not itself navigate or mutate workspace data. Removal or replacement of its definition, or closure of its destination, discards a late result.
- Optional guards contain `signal` and `isCurrent()`. The coordinator checks them before asynchronous work and before applying its result. Aborting prevents late navigation; it does not forcibly cancel a plugin resolver's own work.

Mounted view components receive `workspaceId`, `workspaceName`, `embedded`, `target: { contentId?, revision? }` and retained `presentation`. Emit `presentation` with JSON-compatible view state and `navigate` with a target and optional initial presentation as its second argument. Keep drafts and domain records in their owning stores, not presentation. Layout and navigation presentation are device-local and excluded from workspace synchronization and transfer. Persisted plugin presentation is held in the device-local layout store; host layout retains installation-bound references rather than placing new presentation records in the plugin's portable `.runtime/` directory. Native layout storage resolves those references only against the same installation identity and never recreates a missing owner. Built-in file and conversation presentation remain part of host layout. Clean up subscriptions and other mounted resources with Vue lifecycle hooks. Unmounting a view must not stop workspace-owned execution. Restoring a presentation does not invoke its reveal resolver or start an agent.

Agent tools `open_view`, `reveal_content` and `open_conversation` use the coordinator bound when the tools are created. They cannot choose another workspace, create conversations, send messages or modify files. An unbound or replaced coordinator invalidates those tools; a new workspace lifetime needs newly created tools. When the user requests a new chat with a task, the separate `start_chat` tool uses the same chat handoff as [`host.ai.startChat`](../../client/README.md#plugin-ai-requests).

In a workspace chat, `inspect_workspace_layout({})` returns open tabs and panes with titles, IDs, focus, maximization and history availability. Each pane's `bounds` uses coordinates from 0 (left/top) to 1 (right/bottom) in the underlying tiled layout, even in a maximized or narrow presentation. `conversationPanes` lists `{ tabId, paneId }` for every pane whose current view is the calling chat, including panes in inactive tabs. It does not include history entries. An empty list means the chat is not currently displayed in any pane.

`start_chat` and `start_plugin_development` accept an optional `placement`:

| `kind`          | Destination                                                                                                                                                          |
| --------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `current_pane`  | Open in the focused pane. Back returns to the previous view.                                                                                                         |
| `existing_pane` | Open in the pane selected by `tabId` and `paneId`.                                                                                                                   |
| `new_pane`      | Split next to an existing pane. `edge` is `left`, `right`, `top` or `bottom`. `tabId` defaults to the active tab; `anchorPaneId` defaults to that tab's active pane. |
| `new_tab`       | Open in a newly created tab.                                                                                                                                         |

With `placement`, `opened` reports whether opening was confirmed. A success returns `destination: { tabId, paneId }`. A rejected placement leaves the chat retained and does not change the layout or undo submission. `placementError: "unconfirmed"` means the host did not receive a usable acknowledgment; inspect the layout and retained chat before acting again. Without `placement`, `start_chat` follows ordinary conversation navigation, while `start_plugin_development` starts the assignment without changing views. Setup offers no placement option. The plugin method `host.ai.startChat` retains its existing behavior.

`change_workspace_layout` takes explicit IDs to rename or close a tab, close all tabs other than the named one, go back or forward in a pane, close it, or set whether it is maximized. Closing a pane keeps its tab open. Maximization specifies the desired state. These layout tools do not move panes or close all tabs, and do not modify content or stop conversations.

## Keyboard shortcuts and plugin actions

A plugin UI entry can return `actions` alongside `views`. Each action has a stable local `id`, a user-facing `title`, a `run()` callback, and an explicit `shortcut` choice:

- `false`: the action is callable but does not appear in Keyboard shortcuts.
- `{}`: users can assign a shortcut; it starts unassigned.
- `{ defaults: { macos: "Control+Shift+J", windows: "Control+Shift+J" } }`: users can keep, change or remove the proposed binding. A proposed key is used only when free.

Use a fully qualified ID such as `example:open-guide`. In a render function, `host.actions.bind(id)` supplies `onClick` and the effective `shortcut` prop for `host.ui.SituateButton` and `host.ui.SituateIconButton`. Call it during rendering so changes to the workspace binding are reflected. For custom controls, use `host.actions.shortcut(id)` and `host.actions.run(id)` separately. The latter works even when no key is assigned and returns `false` when the action cannot be started or a built-in action does not apply. A thrown plugin callback error is reported as a rejected call.

Plugins can call their own contributions and built-in IDs from the [keyboard action catalog](../../client/contracts/keyboard-shortcuts.json). `navigation.files`, `navigation.documents`, `navigation.settings` and `navigation.plugins` open the corresponding views; `chat.new` opens a fresh draft without sending. Layout actions called by ID use the active tab or pane unless the action defines another destination. `layout.close-pane` retains its existing behavior: it closes the active tab if it has only one pane. Use `layout.close-only-pane` to close the pane without closing its tab. `layout.rename-tab` opens the tab name dialog. Use `host.navigation` to pass a specific view target or content ID, and `host.layout` when a layout call needs to return a pane handle. Actions from another plugin are not exposed through this API. Live actions are unavailable in plugin previews, and disabled or replaced plugin instances cannot start actions. Feature-detect `host.actions` when supporting app versions without it.

Existing UI entries can continue to return `shortcuts` alongside `views`. Each shortcut has a stable local `id`, a visible `title`, a `run()` handler, and optional `defaults` with `macos` and `windows` bindings. The host stores the user's choices under `<plugin-id>:<id>`. Pick a new ID when adding a different action; keep the ID when only the title or default changes. A default is assigned only when the key is free. Users can assign a different key or remove the binding without changing the plugin. The handler does not run on a suspended, disabled or replaced registration.

```js
export default function createUi(host) {
  if (!host.layout) return {};
  return {
    shortcuts: [
      {
        id: "open-guide",
        title: "Open guide to the right",
        defaults: { macos: "Control+Shift+J", windows: "Control+Shift+J" },
        async run() {
          const result = await host.layout.splitPane("right");
          if (result.status !== "applied") return;
          await host.layout.openInPane(result.pane, {
            kind: "view",
            viewId: "files",
            contentId: "Guide.md",
          });
        },
      },
    ],
  };
}
```

`createTab()`, `switchTab("next" | "previous")`, `splitPane(edge)`, and `focusPane(direction)` act in the plugin's displayed workspace. Edges are `left`, `right`, `top`, and `bottom`. A successful result carries a pane handle, not the current focus. Only the same plugin instance can pass that handle to `openInPane`; closing the pane or invalidating the instance invalidates the handle. An unsuccessful result is `unchanged`, `cancelled`, `unavailable`, or `limit` with `limit: "tabs" | "panes"`. Earlier successful steps are not rolled back if a later call fails. Plugin previews return `unavailable` for these layout operations; they do not act on a live workspace. Feature-detect `host.layout` before returning `shortcuts` if the plugin also supports app versions without this API.

Workspace overrides are in `.situate/keyboard-shortcuts.json`. The version 1 `bindings` object maps `macos` and `windows` to action IDs and key strings. A missing entry uses the default; `null` removes the binding. Use logical key names with modifiers in `Control`, `Alt`, `Shift`, `Meta` order. Settings edit only the current platform; the agent's shortcut tools can change a named platform on request. The file travels with the workspace directory, independently of its content Git history and device-local layout. Transport support for copying workspace configuration is separate from the binding format.

## Plugin themes

An enabled workspace plugin can offer themes alongside the built-in options in **Settings → Appearance → Theme**. Selection is per workspace and device. If the provider is disabled or Situate starts in recovery, it uses the last built-in theme.

See the [theme registration example and rules](../../client/app/src/ai/plugin-design/themes.md) and the [public variable catalog](../../client/app/src/ai/plugin-design/theme-variables.json). In a plugin development chat, `read_plugin_design({ resource: "themes" })` returns both together, with the applicable [brand defaults](../../design/brand/tokens.json).

## File references

[ADR-0012](../architecture/09-architecture-decisions/ADR-0012-unify-git-anchored-file-references.adoc) selects Git-anchored live references for every file, extending [ADR-0010](../architecture/09-architecture-decisions/ADR-0010-git-authoritative-file-history.adoc). Markdown and other files use the same anchored selectors. Unsupported stored formats fail closed and retain overwrite protection. The original no-conversion exception applies only to formats verified never to have shipped publicly; later changes follow [released-version compatibility](../../requirements/data/requirements/REQ-0069-preserve-workspace-version-compatibility.md). Format mismatch never authorizes workspace cleanup, reset or deletion.

`captureReference(workspaceId, path, expectedRevision?)` in `files/reference-operations.ts` captures a newly selected live source through native workspace authorization. When selection comes from an open document, pass its saved `version.revision` to reject replacement between display and capture. Capture selects a source explicitly: never call it automatically to rebind stored references. `workspaceChat(...).addReference(reference)` requires a captured live anchor or a historical revision.

A live file reference retains its original `path` and an `anchorRevision`: the canonical, lowercase, 40-character Git commit ID at capture. This applies to Markdown with or without frontmatter and to other files; `fileId` is not a supported selector. This is distinct from the saved content/blob revision passed as `expectedRevision`.

Do not rewrite a path reference's path or advance its anchor in frontend code. Native resolution follows validated, completed moves through retained Git history and returns the current document path separately. It works without opening or rewriting each conversation and does not change conversation CAS revisions. Copies do not take over the original reference; confirmed deletion and unresolved interruptions prevent path reuse from silently selecting another file. Missing, unsupported or inconsistent history fails closed.

`resolveReference(workspaceId, reference, render?)` returns a verified document at its current path. Use `render: true` only for document display; sending resolves source text without loading linked images. Navigation into the built-in file view also passes `{ reference }` as initial presentation so its loading and polling retain identity rather than reread an unguarded path. Historical references retain their exact path and commit revision.

`workspaceId` belongs to the runtime/IPC reference, not its persisted selector. Native conversation storage omits it in draft, queued-input and stored-run references; layout storage does the same for the built-in file view's `presentation.reference` in every navigation entry, including inactive entries, closed tabs and each pane's separately remembered Files state. On load, native storage binds those local selectors to the authorized current workspace without changing anchors, stored bytes or storage revisions. Device-local layouts are keyed by canonical workspace location; another location does not inherit the source layout. Portable conversation references still resolve against their destination workspace, not the original location's files.

Callers continue sending bound references and must not change their scope or recapture them during restoration. Native writes reject foreign bindings. Malformed or unsupported scope-bearing stored references fail closed without recapture or overwrite. No conversion is supplied for unpublished development formats; supported published formats require compatibility handling or tested migration before their readers are changed. Opaque plugin presentation and user text are not searched or rewritten. Diagnostic workspace IDs are correlation data, never a way to locate or authorize another copy.

Path-only references, epoch/journal fields, mixed identities and malformed anchors are rejected. Unreadable stored conversations retain overwrite protection; loading does not convert their references, recapture paths or replace their records with empty state. Missing files and uncertain interrupted operations never fall back to the current occupant of the old path. Restoration after known deletion requires a new explicit selection; it does not reactivate the old reference. Task UUID resolution remains separate.
