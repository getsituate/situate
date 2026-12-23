# Plugin packages

Use plain JavaScript ES modules and Vue; no npm resolution, downloaded native code or external build pipeline. Split nontrivial code into cohesive local modules by responsibility. Use static imports and re-exports with explicit relative .js paths; ../ may stay within the same package. No extension inference, directory imports, absolute/URL imports, dynamic imports, import.meta, import attributes or circular module imports. All JavaScript modules and declared skills are captured from the same checked revision, with an 8 MiB combined text limit and 1 MiB per file. Prefer targeted reads and edits over unrelated rewrites.

Use `schemaVersion: 3` for every package. Use `kind: "connection"` for a connection, `kind: "source"` for a document source, and `kind: "tool"` for a general plugin. Connections and sources can contribute explicit service exports and an access settings view. They cannot contribute chat tools, skills, workspace views, or reusable UI components. A separate plugin that uses a connection or source declares it in `dependencies`.

`plugin.json` includes `id`, `name`, `description`, and optional `skills` (Markdown paths), `serviceEntry` (code-relative .js module), `uiEntry` (a separate code-relative .js module), `dependencies` (local plugin IDs), `exports` (explicit service RPC names), `components` (explicit UI component export names), and two required declarations: `platforms` (a nonempty array of `macos`, `windows` or `ios`) and `deviceSetup`. At least one skill, serviceEntry or uiEntry is required. Skills-only packages need neither entry. Paths use ASCII letters/digits/dots/underscores/hyphens without traversal or symlinks. Only declare platforms actually implemented and verified; macOS evidence does not qualify iOS.

For a required local program, mount, hardware device or other machine-specific prerequisite, add `"deviceSetup":{"version":1,"instructions":"Locate FFmpeg and verify HEVC support."}` to `plugin.json`. Describe what to verify without device paths, commands or secrets. Increment the positive integer only when prerequisites or the local settings contract change. Set `"deviceSetup":false` when no machine-specific setup is needed, including ordinary account sign-in. Older apps reject manifests with unknown fields or platforms.

Read non-secret device values with `await context.deviceConfig.read("executable")`. For checks use synthetic config fixtures at `device/executable`. Never hardcode device paths in shared code or configuration. After verifying the real prerequisites, use `inspect_plugin` with `operation:"configureDevice"`, the pluginId, incarnation and revision from capture and the complete string map `settings` ({} if verification alone suffices). Do this before checked activation. Use a new version for incompatible settings. The file `situate-plugin-selection-v1.json` in config is reserved for the host.

Declare `minimumAppVersion` in `plugin.json` when a package cannot run without an app capability. Use the first release that supports all required capabilities (three numeric components, no suffix). Situate blocks execution on devices below that version without changing the workspace’s enabled setting. Apps released before this field was introduced reject manifests that use it. Use feature detection instead when the plugin can remain useful on older apps.

## Skills

Give each skill YAML frontmatter with a `name` and `description`. Describe when to use the skill; the assistant sees its body only after selecting it. Older skills without frontmatter use the skill path and plugin description.

## Service entry

Read `read_plugin_development({resource:"sdk-service"})` for the [service SDK](../../plugins/reference/service.md).

serviceEntry default-exports async function defineService({pluginId,scheduling,pluginErrors}), returning {tools:[{name,description,parameters,execute(args,context)}],exports:{name:(args,context)=>result}}. parameters is an object JSON schema. Tools return {content:[{type:"text",text:string}|{type:"image",data:string,mimeType:string}],details?,structuredContent?,isError?}; service exports return serializable data. The factory receives plugin identity and feature flags, not host services. Initialization must have no effects: no network, processes, writes, credential changes, timers or background work. Shared service/UI modules must be pure because they evaluate independently in both realms. Never import the service factory into the UI or retain executable service closures there.

Each invocation receives its own immutable context: {invocationId,signal,files,config,data,credentials,process,network,dependencies:{invoke},errors:{create},progress(value),preview:{open,step,close}}. Use only that invocation's context for its effects; do not retain it for later work or use a global current-invocation variable. Forward context and its signal explicitly through nested calls. context.dependencies.invoke(pluginId,exportName,args) calls only declared dependencies and service exports through native admission. Progress values must be serializable. There is no files.watch API; timers and watchers do not acquire authority by retaining a context. Cancellation can terminate the shared plugin Worker, interrupting other invocations in its generation too. Never automatically redispatch interrupted work.

For a failure that callers can act on, declare fixed public codes on the service, e.g. `...(pluginErrors ? {errorCodes:["incompleteThread"]} : {})`. Use `throw context.errors.create("incompleteThread")` on supported hosts and a normal error on older ones. Never derive codes from inputs, account names or exception text. The host tracks possible effects separately.

### Scheduled work

When the factory receives `scheduling: true`, it can return a `schedules` array next to `tools` and `exports`. Omit the property on older hosts. Use a stable `id`, a short `title` and `description`, a `rule`, a `catchUp` policy, and an `action`. Declare schedules only for work the user has asked to automate. A service initializer or plugin check does not execute the scheduled action.

- Rules: `{kind:"once",at}` or `{kind:"interval",start,seconds}` use Unix milliseconds for `at` and `start`, and whole positive seconds for `seconds`. `{kind:"weekly",time:"08:00",weekdays:[1,2,3,4,5],timeZone:"Europe/Berlin"}` uses Monday = 1 through Sunday = 7. Omit `timeZone` to use the zone at setup. In a daylight-saving gap the occurrence is omitted; in a repeated hour it runs once at the earlier instant.
- Actions: `{kind:"export",name,args}` calls a declared service export. `{kind:"agent",prompt}` starts a new conversation under its normal workspace access. Make the task and its scope explicit in the prompt. It cannot resume an earlier conversation.
- Catch-up: `"skip"` skips missed times; `"latest"` runs only the most recent missed time; `"all"` runs them oldest first. A started run with an unconfirmed outcome never retries automatically. Runs on the same device and schedule execute one at a time.
- A new schedule defaults to the device that activated the plugin revision. If that device is not recorded, the schedule waits for a device to be selected in Activity. `allowMultipleDevices: true` lets the user select several devices. Each runs independently while the workspace is open there. Pausing prevents automatic starts; resuming starts from that time. In Activity, users can run a recurring schedule manually on its assigned device even while it’s paused. A manual run uses the same action and does not change the next scheduled time or consume a missed occurrence. A changed rule or action replaces pending times, not work that has already started.

## UI entry

Read `read_plugin_development({resource:"sdk-view"})` for the [view SDK](../../plugins/reference/view.md). The [host guide](../../plugins/host-api.md), resource `service-host`, includes examples for opening and placing chat drafts.

uiEntry default-exports function defineUI({vue,ui,navigation,service:{invoke},dependencies:{invoke,component}}), returning {views,settings,components:{name:VueComponent},dispose?}. It has no files, credentials, process or network host. Use await service.invoke(exportName,args) for native-admitted calls to this plugin's explicit service exports. await dependencies.invoke(pluginId,exportName,args) calls a declared dependency's service export. dependencies.component(pluginId,name) synchronously obtains an explicitly exported UI component in the UI realm; components do not cross Worker serialization. The manifest exports and components lists are separate. A shared utility module export is neither a service RPC nor a public component by itself.

Views are {id,title:()=>string,icon,component,reveal?}; settings is one such definition, not an array. Prefix IDs with the pluginId and a colon. Set icon to a supported Situate icon name, such as folder, calendar, tasks, notes, chat or settings. component is a Vue component, not a path. Use supplied vue.defineComponent/h/ref/reactive/computed/watch/lifecycle hooks or templates and ui.Situate* components. Components receive workspaceId/workspaceName/embedded/target/presentation and emit presentation/navigate. reveal(contentId,revision?) returns serializable presentation state. Restoring presentation must not perform actions. navigation.open takes a semantic target such as {kind:"view",viewId:pluginId+":main"}; navigation.reveal resolves content. Dispose owned presentation resources. Ordinary Vue views retain their hang/restart limitation; a stoppable service Worker does not make Vue rendering independently stoppable.

### Responsive views

Keep registration cheap. Load the first useful page when the view opens and defer optional details until requested. Filter in the service and return only the fields needed to render or update the view. Preserve relationships to hidden records when filtering. Keep existing content usable during refresh and ignore stale responses.

For many files, scope `context.files.list` to the relevant folders and extensions. Reuse unchanged results in a bounded service cache keyed by path and change token. Invalidate deleted entries and dependent results. Batch cache misses with `readMany`. A token is only a freshness hint; use the file revision for writes.

For reversible changes, show the desired state immediately and mark it pending. Keep confirmed state and newer intent separate. Serialize writes to the same file using the latest confirmed revision; leave unrelated items usable. Track pending work outside the mounted component. Use stable IDs, not row positions. For irreversible actions, show progress and wait for confirmation. Never merge or replay independent actions such as sends.

For a small, unambiguous text change, use `context.files.edit` if available. After a workspace file save, update affected records from `change.after` and `change.afterRevision` instead of reloading the collection. Report a save warning without repeating the write. On definite failure, restore confirmed state without discarding newer input. If the result is uncertain, read back the authoritative state before deciding what remains to do. Surface unresolved errors and keep recovery available.

## Minimal entries

`service.js` (declare `greeting` in the manifest's `exports`):

```js
export default async function defineService() {
  return { exports: { greeting: async () => ({ text: "Hello" }) } };
}
```

`ui.js` (for plugin ID `sample`):

```js
export default function defineUI({ vue }) {
  return {
    views: [
      {
        id: "sample:main",
        title: () => "Sample",
        icon: "folder",
        component: vue.defineComponent({
          setup: () => () => vue.h("p", "Sample"),
        }),
      },
    ],
  };
}
```
