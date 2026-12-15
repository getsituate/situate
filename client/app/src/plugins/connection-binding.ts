export type ConnectionRequest = <T>(
  request: Record<string, unknown>,
) => Promise<T>;

export type Rebind<T> = (request: ConnectionRequest, signal: AbortSignal) => T;

const bindings = new WeakMap<object, Rebind<object>>();

export function bindConnection<T extends object>(
  handle: T,
  rebind: Rebind<T>,
): T {
  bindings.set(handle, rebind);
  return handle;
}

export function connectionBinding<T extends object>(handle: T) {
  return bindings.get(handle) as Rebind<T> | undefined;
}
