import { enableAutoUnmount, type VueWrapper } from "@vue/test-utils";
import { afterEach, vi } from "vitest";

enableAutoUnmount(afterEach);
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

export function pendingResponse() {
  let resolve!: (response: Response) => void;
  const promise = new Promise<Response>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

export function respond(...responses: (Response | Promise<Response>)[]) {
  const send = vi.fn<typeof fetch>();
  for (const response of responses)
    send.mockReturnValueOnce(Promise.resolve(response));
  vi.stubGlobal("fetch", send);
  return send;
}

export const failure = (status: number) => new Response(null, { status });

export function stubDialog(wrapper: VueWrapper) {
  const dialog = wrapper.get("dialog").element;
  dialog.showModal = () => {
    dialog.open = true;
  };
  dialog.close = () => {
    dialog.open = false;
    dialog.dispatchEvent(new Event("close"));
  };
  return dialog;
}
