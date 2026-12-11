/* global window */
import { invoke as original } from "@situate-native-ios/actual-core";
import { createIpcTrace } from "./native-ios-ipc-trace.mjs";
export * from "@situate-native-ios/actual-core";

let pending = Promise.resolve();
const trace = createIpcTrace(original, (ipcTrace) => {
  pending = pending
    .then(() => original("mobile_smoke_ipc_trace", { ipcTrace }))
    .catch(() => {});
});
window.nativeIOSCloseTrace = trace;
export const invoke = (...args) => trace.invoke(...args);
