# Plugin check SDK

## `plugin`

Inspect and exercise the captured plugin under synthetic fixtures.

- `plugin.tools`

  ```text
  PluginToolDescriptor[]
  ```

  Read tool descriptors from the captured plugin revision.

- `plugin.skills`

  ```text
  readonly Readonly<{ path: string; text: string; }>[]
  ```

  Read the captured skill paths and text.

- `plugin.skill`

  ```text
  (path: string) => string
  ```

  Read a captured skill by its exact path.

- `plugin.invokeTool`

  ```text
  (name: string, args: unknown) => Promise<unknown>
  ```

  Call a captured tool by its local name.

- `plugin.invokeExport`

  ```text
  (name: string, args: unknown) => Promise<unknown>
  ```

  Call a captured service export by name.

- `host`

  ```text
  PluginInvocationContext
  ```

  The invocation host with synthetic resources. See the service SDK reference.

- `preview`

  ```text
  { open(request: { viewId: string; }): Promise<true>; step(request: { action: "read"; selector?: string; } | { action: "click"; selector: string; } | { action: "fill"; selector: string; value: string; } | { action: "capture"; }): Promise<string | true | { captured: true; mimeType: "image/png"; }>; close(): Promise<true>; }
  ```

  The same preview object as host.preview. See the service SDK reference for its methods.

## `assert`

Verify check outcomes. A caught assertion failure still fails the check.

- `assert.ok`

  ```text
  (value: unknown) => void
  ```

  Require a truthy value.

- `assert.equal`

  ```text
  (actual: unknown, expected: unknown) => void
  ```

  Compare two values structurally.

## Request and result types

```text
interface PluginToolDescriptor {
  name: string;
  description: string;
  parameters: Record<string, unknown>;
}
```
