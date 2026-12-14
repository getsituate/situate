export type ProtocolCall = <T>(action: string, input: unknown) => Promise<T>;

export function protocolCall(
  protocol: string,
  request: <T>(value: Record<string, unknown>) => Promise<T>,
): ProtocolCall {
  return (action, input) =>
    request({ operation: "protocol", protocol, request: { action, input } });
}
