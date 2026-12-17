import {
  accountSessions,
  approver,
  signedInAccounts,
  signInDevice,
  type Session,
  type SessionStore,
} from "./sessions";
import type { Workspace } from "../workspaces/api";
import {
  exampleLongNoteConflict,
  exampleSyncConflicts,
  type SyncConflict,
  type SyncConflictChoice,
} from "./conflicts";

export const personalAccount = "private@example.com";
export const workAccount = "work@example.com";
export const emailCode = "123456";
const firstPairingCode = 846291;
const requestingDevice = "Studio laptop";
export const exampleFolder = "/Example/Workspaces";

export const synchronizationScenarios = [
  { id: "sync-settings-signed-out", label: "Settings, signed out" },
  { id: "sync-settings-signed-in", label: "Settings, signed in, sync off" },
  {
    id: "sync-settings-local-two-accounts",
    label: "Settings, two accounts, sync off",
  },
  { id: "sync-settings-disconnected-copy", label: "Local copy, disconnected" },
  {
    id: "sync-settings-service-changed",
    label: "Previous sync service unavailable",
  },
  { id: "sync-settings-account-changed", label: "New account, same email" },
  { id: "sync-settings-account-deleted", label: "Account deletion confirmed" },
  {
    id: "sync-settings-access-unknown",
    label: "Access to the synced copy unconfirmed",
  },
  {
    id: "sync-settings-two-accounts",
    label: "Settings, work and personal accounts",
  },
  { id: "sync-no-open-workspace", label: "No workspace open" },
  {
    id: "sync-no-open-workspace-two-accounts",
    label: "No workspace open, two accounts",
  },
  { id: "sync-working-current", label: "Up to date" },
  { id: "sync-working-offline", label: "Offline changes" },
  { id: "sync-working-upload-interrupted", label: "Upload interrupted" },
  { id: "sync-working-conflict", label: "Sync conflict" },
  { id: "sync-working-long-conflict", label: "Long note conflict" },
] as const;

export function isSynchronizationScenario(id: string | undefined): boolean {
  return synchronizationScenarios.some((scenario) => scenario.id === id);
}

export type SyncMode = "settings" | "bring" | "manage" | "account";
export type SyncStatus = "idle" | "sending" | "offline" | "conflict" | "limit";
export type SyncIntent =
  "setup" | "resume" | "reconnect" | "replace" | "restart" | "account";
export type SyncStep =
  | "overview"
  | "account"
  | "sign-in"
  | "verify"
  | "create-account"
  | "next"
  | "match-copy"
  | "pair"
  | "use-key"
  | "location"
  | "reconnect-copy"
  | "downloading"
  | "download-paused"
  | "recovery-options"
  | "restart-confirm"
  | "restart-key"
  | "restart-upload"
  | "restart-code"
  | "restart-replace"
  | "account-settings"
  | "reauthenticate"
  | "delete-account-code"
  | "conflicts";

export type ManagementResult =
  "confirm" | "unconfirmed" | "lost-reply" | "still-active";
type OtherConfirmation = { kind: "stop" | "use-local" };

type Confirmation =
  | {
      kind: "end-session";
      account: string;
      callerId: number;
      target: Session;
      result?: ManagementResult;
    }
  | OtherConfirmation
  | { kind: "sign-out" | "delete-account" }
  | {
      kind: "delete-copy";
      remoteId: string;
      account: string;
      verification: null | { code: string } | "verified";
    };

export type SyncProblem =
  | "approval-declined"
  | "approval-expired"
  | "codes-differ"
  | "download-interrupted"
  | "folder-exists"
  | "conflict-apply"
  | "session-unconfirmed"
  | "caller-changed"
  | "session-active"
  | "session-expired"
  | "sign-out-unconfirmed"
  | "deletion-unconfirmed"
  | "key-replacement-failed"
  | "key-replacement-unconfirmed"
  | "restart-verification-expired"
  | "copy-needs-reconciliation"
  | "previous-copy-unconfirmed";
export type KeyReplacementOutcome = "confirmed" | "failed" | "unconfirmed";

export type PairingRequest = {
  id: number;
  workspace: string;
  requester: string;
  approver: string;
  approverId: number;
  requesterId: number;
  code: string;
  approvalCode: string;
  comparison:
    "requested" | "ready" | "requesterConfirmed" | "approverConfirmed";
  status:
    "pending" | "approved" | "declined" | "expired" | "mismatch" | "cancelled";
};

export type SyncPage = {
  mode: SyncMode;
  workspaceId: string | null;
  remoteId: string | null;
  account: string | null;
  step: SyncStep;
  intent: SyncIntent;
  email: string | null;
  confirmation: Confirmation | null;
  sessionList?: Session[];
  sessionNotice?: "ended" | "changed" | "gone";
  uncertainSession?: number;
  approvalDevice: boolean;
  pairing: PairingRequest | null;
  problem: SyncProblem | null;
  location: string | null;
  deleteVerified: boolean;
  downloadFromManagement?: boolean;
  recoveryKeyReplaced?: boolean;
  replacementKey?: number;
  deletedAccount?: string;
  restart?: {
    key: number;
    oldCopy: string;
    workspaceId: string;
    upload: UploadProgress;
    verification?: { code: string; issuedAt: number; verified: boolean };
  };
};

export function canSimulateManagementOutcome(page: SyncPage | null) {
  if (!page || page.problem) return false;
  const kind = page.confirmation?.kind;
  return (
    kind === "end-session" ||
    kind === "sign-out" ||
    (kind === "delete-copy" &&
      page.confirmation?.verification === "verified") ||
    (kind === "delete-account" && page.deleteVerified)
  );
}

export type UploadProgress = {
  uploadedMegabytes: number;
  totalMegabytes: number;
};

function exampleUpload(uploadedMegabytes = 0): UploadProgress {
  return { uploadedMegabytes, totalMegabytes: 640 };
}

export type SyncRemote = {
  id: string;
  sourceId: string;
  localCopyIds?: string[];
  name: string;
  account: string;
  members: string[];
  key: number;
  pendingKey?: number;
  ready: boolean;
  upload?: UploadProgress;
};
export type UnavailableBinding = {
  cause:
    | "service-changed"
    | "account-changed"
    | "account-deleted"
    | "access-unknown";
  previous: SyncRemote;
  lastSyncedAt?: number;
  localOnly: boolean;
};

export type SyncStore = SessionStore & {
  registered: string[];
  remotes: SyncRemote[];
  links: Record<string, string>;
  unavailableBindings: Partial<Record<string, UnavailableBinding>>;
  supersededCopies: string[];
  statuses: Record<string, SyncStatus>;
  lastSyncedAt: Record<string, number>;
  conflicts: Record<string, SyncConflict[]>;
  resolutions: Record<
    string,
    { conflict: SyncConflict; choice: SyncConflictChoice }[]
  >;
  nextKey: number;
  nextPairing: number;
  nextCopyVerificationCode: number;
};

export function createSyncStore(scenario: string): SyncStore {
  const working = scenario.startsWith("sync-working-");
  const uploadInterrupted = scenario === "sync-working-upload-interrupted";
  const signedInWithoutSync = scenario === "sync-settings-signed-in";
  const linked = working || scenario === "sync-settings-two-accounts";
  const replacementDevice = scenario === "sync-no-open-workspace-two-accounts";
  const conflicts =
    scenario === "sync-working-long-conflict"
      ? [exampleLongNoteConflict()]
      : scenario === "sync-working-conflict"
        ? exampleSyncConflicts()
        : null;
  const unavailableExamples: Partial<
    Record<string, UnavailableBinding["cause"]>
  > = {
    "sync-settings-service-changed": "service-changed",
    "sync-settings-account-changed": "account-changed",
    "sync-settings-account-deleted": "account-deleted",
    "sync-settings-access-unknown": "access-unknown",
  };
  const unavailable = unavailableExamples[scenario];
  const previous = {
    id: "previous-field-notes",
    sourceId: "sample-1",
    name: "Field notes",
    account: personalAccount,
    members: ["home", "local"],
    key: 1,
    ready: true,
  };
  const accounts =
    signedInWithoutSync ||
    scenario === "sync-settings-disconnected-copy" ||
    unavailable === "account-changed" ||
    unavailable === "access-unknown"
      ? [personalAccount]
      : scenario.endsWith("-two-accounts") || working
        ? [personalAccount, workAccount]
        : [];
  const registered =
    unavailable === "service-changed"
      ? []
      : unavailable === "account-deleted"
        ? [workAccount]
        : [personalAccount, workAccount];
  const sessions: SessionStore = { sessions: [], nextSession: 1 };
  for (const address of accounts)
    signInDevice(sessions, address, "local", "Studio laptop");
  if (
    registered.includes(personalAccount) &&
    unavailable !== "account-changed"
  ) {
    signInDevice(sessions, personalAccount, "home", "Home Mac");
    if (replacementDevice) {
      signInDevice(sessions, personalAccount, "travel", "Travel Mac");
      signInDevice(sessions, personalAccount, "spare", "Travel Mac");
    }
  }
  if (registered.includes(workAccount))
    signInDevice(sessions, workAccount, "office", "Office laptop");
  return {
    ...sessions,
    registered,
    remotes: [
      {
        id: "sample-1",
        sourceId: "sample-1",
        name: "Field notes",
        account: personalAccount,
        members: [
          "home",
          ...(linked ? ["local"] : replacementDevice ? ["travel"] : []),
        ],
        key: 1,
        ready: true,
        ...(uploadInterrupted ? { upload: exampleUpload(240) } : {}),
      },
      {
        id: "garden-journal",
        sourceId: "garden-journal",
        name: "Garden journal",
        account: personalAccount,
        members: ["home", ...(replacementDevice ? ["travel"] : [])],
        key: 3,
        ready: true,
      },
      {
        id: "sample-2",
        sourceId: "sample-2",
        name: "Reading room",
        account: workAccount,
        members: ["office", ...(linked ? ["local"] : [])],
        key: 2,
        ready: true,
      },
    ].filter((item) =>
      !unavailable
        ? item.id !== "sample-1" ||
          (!signedInWithoutSync &&
            scenario !== "sync-settings-local-two-accounts" &&
            scenario !== "sync-settings-signed-out")
        : unavailable !== "service-changed" && item.account !== personalAccount,
    ),
    links: linked ? { "sample-1": "sample-1", "sample-2": "sample-2" } : {},
    unavailableBindings: unavailable
      ? {
          "sample-1": {
            cause: unavailable,
            previous,
            lastSyncedAt: Date.UTC(2026, 9, 14, 9, 18),
            localOnly: false,
          },
        }
      : {},
    supersededCopies: [],
    statuses: working
      ? {
          "sample-1": conflicts
            ? "conflict"
            : uploadInterrupted || scenario === "sync-working-offline"
              ? "offline"
              : "idle",
        }
      : {},
    lastSyncedAt: linked
      ? {
          "sample-1": Date.UTC(2026, 9, 14, 9, 18),
          "sample-2": Date.UTC(2026, 9, 14, 9, 23),
        }
      : {},
    conflicts: conflicts ? { "sample-1": conflicts } : {},
    resolutions: {},
    nextKey: 10,
    nextPairing: 1,
    nextCopyVerificationCode: 710001,
  };
}

export function startSyncConflictReview(store: SyncStore, workspaceId: string) {
  if (!store.conflicts[workspaceId]?.length) {
    store.conflicts[workspaceId] = exampleSyncConflicts();
    delete store.resolutions[workspaceId];
  }
  store.statuses[workspaceId] = "conflict";
}

export function matchesLocalCopy(remote: SyncRemote, id: string | null) {
  return (
    id === remote.id ||
    id === remote.sourceId ||
    (id !== null && remote.localCopyIds?.includes(id) === true)
  );
}

export function canDownloadSeparateCopy(store: SyncStore, remote: SyncRemote) {
  return !Object.values(store.links).includes(remote.id);
}

export function linkedRemote(store: SyncStore, id: string | undefined) {
  return store.remotes.find((remote) => id && remote.id === store.links[id]);
}

export function isRestartVerificationCurrent(issuedAt: number, now: number) {
  return now >= issuedAt && now - issuedAt < 10 * 60 * 1000;
}

export function needsSyncReconciliation(store: SyncStore, id: string) {
  return store.supersededCopies.includes(store.links[id] ?? "");
}

export function syncedWorkspaces(store: SyncStore, account: string | null) {
  if (!account || !signedInAccounts(store).includes(account)) return [];
  return store.remotes.filter((item) => item.account === account && item.ready);
}

export function recoveryKey(version: number): string {
  return `SITUATE-DEMO-${String(version).padStart(4, "0")}`;
}

export function openSyncPage(
  mode: SyncMode,
  workspaceId: string | null,
  accounts: readonly string[],
): SyncPage {
  return {
    mode,
    workspaceId,
    remoteId: null,
    account: mode !== "settings" && accounts.length === 1 ? accounts[0]! : null,
    step:
      mode === "account"
        ? "account-settings"
        : mode !== "settings" && !accounts.length
          ? "sign-in"
          : "overview",
    intent: mode === "account" ? "account" : "setup",
    email: null,
    confirmation: null,
    approvalDevice: false,
    pairing: null,
    problem: null,
    location: null,
    deleteVerified: false,
  };
}

export type SyncAction =
  | {
      type:
        | "setup"
        | "reconnect"
        | "replace"
        | "resume"
        | "restart"
        | "cancel-setup"
        | "back";
    }
  | {
      type: "account-action";
      operation:
        | "sessions"
        | "reauthenticate"
        | "sign-out-here"
        | "sign-out"
        | "delete-account";
      email: string;
    }
  | {
      type: "choose-account" | "request-code";
      email: string;
    }
  | {
      type:
        | "add-account"
        | "create-account"
        | "account-settings"
        | "open-account"
        | "conflicts"
        | "check-previous-copy";
    }
  | {
      type: "resolve-conflict";
      id: string;
      revision: number;
      choice: SyncConflictChoice;
      fail?: boolean;
    }
  | { type: "verify-code"; code: string }
  | { type: "start-restart-upload"; key: number }
  | { type: "verify-restart-code"; key: number; code: string; now: number }
  | {
      type: "restart-upload-step" | "publish-restart";
      key: number;
      now: number;
    }
  | { type: "choose-workspace"; id: string }
  | {
      type:
        | "pair"
        | "pair-side"
        | "cancel-pair"
        | "dismiss-problem"
        | "use-key"
        | "recovery-options";
    }
  | {
      type:
        | "approve"
        | "confirm-match"
        | "reject"
        | "expire-pair"
        | "change-approval-code";
      requestId: number;
    }
  | {
      type: "key-saved" | "check-recovery-key";
      outcome?: KeyReplacementOutcome;
    }
  | { type: "verify-key"; key: string }
  | { type: "download"; folder: string }
  | { type: "finish-download"; completedAt: number }
  | {
      type:
        | "interrupt-download"
        | "resume-download"
        | "open-local-copy"
        | "download-separate-copy"
        | "download-first";
    }
  | {
      type: "confirm";
      confirmation: OtherConfirmation | { kind: "delete-copy" };
    }
  | { type: "review-session"; id: number }
  | { type: "refresh-sessions" | "close-sessions" }
  | { type: "accept-confirm"; unconfirmed?: boolean }
  | {
      type: "dismiss-confirm" | "cancel-account-task";
    };

function overview(page: SyncPage) {
  page.step = "overview";
  page.intent = "setup";
  page.email = null;
  page.confirmation = null;
  page.approvalDevice = false;
  page.pairing = null;
  page.problem = null;
  page.location = null;
  page.remoteId = null;
  page.deleteVerified = false;
  page.downloadFromManagement = false;
  page.recoveryKeyReplaced = false;
  delete page.replacementKey;
  delete page.restart;
  if (page.mode === "settings") page.account = null;
  else page.workspaceId = null;
}

export function applySyncAction(
  page: SyncPage,
  store: SyncStore,
  action: SyncAction,
  known: readonly Workspace[],
): Workspace | undefined {
  const accounts = signedInAccounts(store);
  const local = known.find(({ id }) => id === page.workspaceId);
  const unavailable = local && store.unavailableBindings[local.id];
  const remote =
    store.remotes.find(({ id }) => id === page.remoteId) ??
    linkedRemote(store, page.workspaceId ?? undefined);
  const selected = remote?.account === page.account ? remote : undefined;
  const restarting =
    page.intent === "restart" &&
    page.mode === "settings" &&
    local &&
    !store.links[local.id] &&
    local.id === page.restart?.workspaceId &&
    selected &&
    selected.id === page.remoteId &&
    selected.id === page.restart.oldCopy &&
    selected.ready &&
    accounts.includes(selected.account) &&
    matchesLocalCopy(selected, local.id)
      ? page.restart
      : undefined;
  const deletableCopy =
    page.mode === "settings" && page.step === "overview"
      ? linkedRemote(store, page.workspaceId ?? undefined)
      : page.mode === "manage" &&
          page.step === "next" &&
          selected?.id === page.remoteId
        ? selected
        : undefined;
  const copyDeletion =
    page.confirmation?.kind === "delete-copy" ? page.confirmation : null;
  const matchesCopyDeletion =
    !!copyDeletion &&
    deletableCopy?.id === copyDeletion.remoteId &&
    deletableCopy.account === copyDeletion.account &&
    accounts.includes(copyDeletion.account);
  const canReplaceKey = !!(
    page.mode === "settings" &&
    local &&
    remote &&
    store.links[local.id] === remote.id &&
    remote.members.includes("local") &&
    accounts.includes(remote.account)
  );
  function finishKeyReplacement(
    item: SyncRemote,
    version: number,
    outcome: KeyReplacementOutcome = "confirmed",
  ) {
    overview(page);
    if (outcome === "unconfirmed") {
      item.pendingKey = version;
      page.problem = "key-replacement-unconfirmed";
      return;
    }
    delete item.pendingKey;
    if (outcome === "failed") {
      page.problem = "key-replacement-failed";
      return;
    }
    item.key = version;
    page.recoveryKeyReplaced = true;
  }
  function refreshSessions(account: string) {
    page.sessionList = accountSessions(store, account);
    delete page.sessionNotice;
    if (!page.sessionList.length) {
      page.problem = "session-expired";
      return;
    }
    if (page.uncertainSession === undefined) return;
    if (page.sessionList.some((item) => item.id === page.uncertainSession))
      page.problem = "session-active";
    else page.sessionNotice = "gone";
    delete page.uncertainSession;
  }
  function signIn() {
    if (!page.email) return;
    signInDevice(store, page.email, "local", "Studio laptop");
    page.account = page.email;
    page.email = null;
    if (page.intent === "account") {
      delete page.deletedAccount;
      page.step = "account-settings";
    } else if (page.intent === "resume") overview(page);
    else page.step = page.mode === "settings" ? "account" : "overview";
  }
  function refuseUnreconciledCopy() {
    if (!local || !needsSyncReconciliation(store, local.id)) return false;
    page.problem = "copy-needs-reconciliation";
    return true;
  }
  function unlock() {
    if (refuseUnreconciledCopy()) {
      page.step = "next";
      page.approvalDevice = false;
      page.pairing = null;
      return;
    }
    page.step =
      page.mode === "settings" || local ? "reconnect-copy" : "location";
  }
  const pairing = page.pairing;
  const isPending = pairing?.status === "pending" && page.step === "pair";
  function finishPairing(
    status: PairingRequest["status"],
    problem: SyncProblem | null = null,
  ) {
    if (!pairing) return;
    pairing.status = status;
    page.problem = problem;
    if (status === "approved") unlock();
    else page.step = "next";
  }
  function freshCopyCode() {
    return String(store.nextCopyVerificationCode++ % 1000000).padStart(6, "0");
  }
  function expireRestartVerification(issuedAt: number, now: number) {
    if (isRestartVerificationCurrent(issuedAt, now)) return false;
    overview(page);
    page.problem = "restart-verification-expired";
    return true;
  }
  function clearSyncHistory(id: string) {
    delete store.lastSyncedAt[id];
    delete store.conflicts[id];
    delete store.resolutions[id];
  }
  function link(item: Workspace, remoteId: string, status: SyncStatus) {
    if (store.links[item.id] !== remoteId) clearSyncHistory(item.id);
    store.links[item.id] = remoteId;
    store.statuses[item.id] = status;
  }
  function removeRemote(id: string) {
    store.remotes = store.remotes.filter((item) => item.id !== id);
    for (const [localId, remoteId] of Object.entries(store.links)) {
      if (remoteId !== id) continue;
      delete store.links[localId];
      delete store.statuses[localId];
      clearSyncHistory(localId);
    }
  }
  switch (action.type) {
    case "check-previous-copy":
      if (
        page.mode === "settings" &&
        page.step === "overview" &&
        unavailable?.cause === "access-unknown" &&
        !unavailable.localOnly
      )
        page.problem = "previous-copy-unconfirmed";
      break;
    case "setup":
    case "reconnect":
      if (page.mode !== "settings" || !local || linkedRemote(store, local.id))
        break;
      if (
        unavailable &&
        (!unavailable.localOnly || action.type === "reconnect")
      )
        break;
      if (action.type === "setup" && refuseUnreconciledCopy()) break;
      page.intent = action.type;
      page.step = accounts.length ? "account" : "sign-in";
      page.account = accounts.length === 1 ? accounts[0]! : null;
      break;
    case "replace":
      if (
        !canReplaceKey ||
        !remote ||
        remote.pendingKey !== undefined ||
        page.step !== "overview" ||
        page.problem
      )
        break;
      page.recoveryKeyReplaced = false;
      page.replacementKey = store.nextKey++;
      page.intent = "replace";
      page.account = remote.account;
      page.step = "next";
      break;
    case "check-recovery-key":
      if (
        canReplaceKey &&
        remote?.pendingKey !== undefined &&
        page.step === "overview" &&
        !page.problem
      )
        finishKeyReplacement(remote, remote.pendingKey, action.outcome);
      break;
    case "resume":
      if (!remote) break;
      page.intent = "resume";
      page.email = remote.account;
      page.step = "sign-in";
      break;
    case "choose-account":
      if (
        (page.mode === "settings" && page.step !== "account") ||
        page.step === "account-settings" ||
        page.step === "reauthenticate" ||
        page.step === "delete-account-code" ||
        !accounts.includes(action.email)
      )
        break;
      if (copyDeletion && action.email !== copyDeletion.account)
        page.confirmation = null;
      page.account = action.email;
      if (page.mode === "settings")
        page.step = page.intent === "reconnect" ? "match-copy" : "next";
      else page.workspaceId = null;
      break;
    case "add-account":
      if (page.intent === "account") page.account = null;
      page.email = null;
      page.step = "sign-in";
      break;
    case "request-code":
      if (page.step === "reauthenticate") {
        if (action.email === page.account && accounts.includes(action.email))
          page.email = action.email;
        break;
      }
      if (page.step !== "sign-in") break;
      page.email = action.email.trim().toLowerCase();
      page.step = "verify";
      break;
    case "verify-code":
      if (copyDeletion) {
        const verification = copyDeletion.verification;
        if (
          matchesCopyDeletion &&
          verification &&
          verification !== "verified" &&
          action.code.trim() === verification.code
        )
          copyDeletion.verification = "verified";
        break;
      }
      if (action.code.trim() !== emailCode) break;
      if (page.step === "delete-account-code") {
        if (!page.account || !accounts.includes(page.account)) break;
        page.step = "account-settings";
        page.deleteVerified = true;
        page.confirmation = { kind: "delete-account" };
      } else if (page.step === "reauthenticate") {
        if (
          !page.email ||
          page.account !== page.email ||
          !accounts.includes(page.email)
        )
          break;
        signInDevice(store, page.email, "local", "Studio laptop");
        page.email = null;
        page.step = "account-settings";
      } else if (page.step === "verify" && page.email) {
        if (!store.registered.includes(page.email))
          page.step = "create-account";
        else signIn();
      }
      break;
    case "create-account":
      if (page.step !== "create-account" || !page.email) break;
      store.registered.push(page.email);
      signIn();
      break;
    case "choose-workspace": {
      const item = syncedWorkspaces(store, page.account).find(
        ({ id }) => id === action.id,
      );
      if (!item) break;
      if (
        page.mode === "settings" &&
        (page.intent !== "reconnect" ||
          !matchesLocalCopy(item, local?.id ?? null))
      )
        break;
      if (page.mode !== "settings")
        page.workspaceId =
          known.find(({ id }) => store.links[id] === item.id)?.id ??
          known.find(({ id }) => matchesLocalCopy(item, id))?.id ??
          null;
      if (copyDeletion && item.id !== copyDeletion.remoteId)
        page.confirmation = null;
      page.remoteId = action.id;
      page.pairing = null;
      page.problem = null;
      page.location = null;
      page.step = "next";
      break;
    }
    case "pair": {
      if (page.step !== "next" || !selected) break;
      const peer = approver(store, selected);
      const requester = store.sessions.find(
        (session) =>
          session.account === selected.account &&
          session.registration === "local",
      );
      if (!peer || !requester) break;
      const id = store.nextPairing++;
      const digits = String((firstPairingCode + id - 1) % 1000000).padStart(
        6,
        "0",
      );
      const code = `${digits.slice(0, 3)} ${digits.slice(3)}`;
      page.pairing = {
        id,
        workspace: selected.name,
        approver: peer.hostname,
        approverId: peer.id,
        requesterId: requester.id,
        requester: requestingDevice,
        code,
        approvalCode: code,
        comparison: "requested",
        status: "pending",
      };
      page.problem = null;
      page.step = "pair";
      page.approvalDevice = false;
      break;
    }
    case "pair-side":
      if (isPending || page.approvalDevice) {
        page.approvalDevice = !page.approvalDevice;
        if (isPending && pairing.comparison === "requested")
          pairing.comparison = "ready";
      }
      break;
    case "change-approval-code":
      if (isPending && pairing?.id === action.requestId)
        pairing.approvalCode =
          pairing.approvalCode === pairing.code
            ? `${pairing.code.slice(0, -1)}${(Number(pairing.code.slice(-1)) + 1) % 10}`
            : pairing.code;
      break;
    case "approve":
    case "confirm-match":
    case "reject": {
      const requiresApprover =
        action.type === "approve" || action.type === "reject";
      if (
        !isPending ||
        pairing.id !== action.requestId ||
        pairing.comparison === "requested" ||
        page.approvalDevice !== requiresApprover ||
        !selected
      )
        break;
      if (
        !store.sessions.some(
          (session) =>
            session.id === pairing.requesterId &&
            session.account === selected.account &&
            session.registration === "local",
        ) ||
        !store.sessions.some(
          (session) =>
            session.id === pairing.approverId &&
            session.account === selected.account &&
            selected.members.includes(session.registration),
        )
      )
        finishPairing("expired", "approval-expired");
      else if (pairing.code !== pairing.approvalCode)
        finishPairing("mismatch", "codes-differ");
      else if (action.type === "reject")
        finishPairing("declined", "approval-declined");
      else {
        const confirmed = page.approvalDevice
          ? "approverConfirmed"
          : "requesterConfirmed";
        if (pairing.comparison === "ready") pairing.comparison = confirmed;
        else if (pairing.comparison !== confirmed) finishPairing("approved");
      }
      break;
    }
    case "expire-pair":
      if (isPending && pairing?.id === action.requestId)
        finishPairing("expired", "approval-expired");
      break;
    case "cancel-pair":
      if (isPending && !page.approvalDevice) finishPairing("cancelled");
      break;
    case "dismiss-problem":
      page.problem = null;
      break;
    case "use-key":
      if (isPending && !page.approvalDevice) finishPairing("cancelled");
      page.step = "use-key";
      break;
    case "verify-key":
      if (
        page.step === "use-key" &&
        selected &&
        action.key.trim() === recoveryKey(selected.key)
      )
        unlock();
      break;
    case "download-first":
      if (page.mode === "manage" && selected?.ready && !local) {
        page.confirmation = null;
        page.downloadFromManagement = true;
        page.mode = "bring";
      }
      break;
    case "download-separate-copy":
      if (
        page.mode === "bring" &&
        page.step === "reconnect-copy" &&
        local &&
        selected &&
        canDownloadSeparateCopy(store, selected)
      )
        page.step = "location";
      break;
    case "download": {
      if (
        page.mode !== "bring" ||
        !selected ||
        !canDownloadSeparateCopy(store, selected) ||
        page.step !== "location" ||
        !action.folder.trim()
      )
        break;
      const location = `${action.folder.trim().replace(/\/+$/, "")}/${selected.name}`;
      if (known.some((workspace) => workspace.display === location)) {
        page.problem = "folder-exists";
        break;
      }
      page.location = location;
      page.step = "downloading";
      break;
    }
    case "interrupt-download":
      if (page.step === "downloading") {
        page.step = "download-paused";
        page.problem = "download-interrupted";
      }
      break;
    case "resume-download":
      if (page.step === "download-paused" && !page.problem && page.location)
        page.step = "downloading";
      break;
    case "finish-download": {
      if (!selected || page.step !== "downloading" || !page.location) break;
      let id = selected.id;
      for (let copy = 2; known.some((item) => item.id === id); copy++)
        id = `${selected.id}-copy-${copy}`;
      if (id !== selected.id && !selected.localCopyIds?.includes(id))
        (selected.localCopyIds ??= []).push(id);
      const downloaded = {
        id,
        name: selected.name,
        display: page.location,
      };
      if (!selected.members.includes("local")) selected.members.push("local");
      link(downloaded, selected.id, "idle");
      store.lastSyncedAt[downloaded.id] = action.completedAt;
      return downloaded;
    }
    case "open-local-copy":
      if (
        !local ||
        !selected ||
        page.step !== "reconnect-copy" ||
        !matchesLocalCopy(selected, local.id) ||
        refuseUnreconciledCopy()
      )
        break;
      if (!selected.members.includes("local")) selected.members.push("local");
      link(local, selected.id, "sending");
      overview(page);
      return local;
    case "recovery-options":
      if (page.step === "next" && selected) page.step = "recovery-options";
      break;
    case "restart":
      if (
        page.mode !== "settings" ||
        (page.intent !== "reconnect" && page.intent !== "restart") ||
        !local ||
        !selected ||
        selected.id !== page.remoteId ||
        !accounts.includes(selected.account) ||
        !matchesLocalCopy(selected, local.id) ||
        !["recovery-options", "restart-confirm"].includes(page.step)
      )
        break;
      if (refuseUnreconciledCopy() || store.links[local.id]) break;
      page.intent = "restart";
      if (page.step === "restart-confirm") {
        page.restart = {
          key: store.nextKey++,
          oldCopy: selected.id,
          workspaceId: local.id,
          upload: exampleUpload(),
        };
        page.step = "restart-key";
      } else page.step = "restart-confirm";
      break;
    case "start-restart-upload":
      if (page.step === "restart-key" && restarting?.key === action.key)
        page.step = "restart-upload";
      break;
    case "restart-upload-step": {
      if (page.step !== "restart-upload" || restarting?.key !== action.key)
        break;
      const upload = restarting.upload;
      upload.uploadedMegabytes = Math.min(
        upload.totalMegabytes,
        upload.uploadedMegabytes + 80,
      );
      if (upload.uploadedMegabytes === upload.totalMegabytes) {
        restarting.verification = {
          code: freshCopyCode(),
          issuedAt: action.now,
          verified: false,
        };
        page.step = "restart-code";
      }
      break;
    }
    case "verify-restart-code": {
      const verification = restarting?.verification;
      if (
        page.step !== "restart-code" ||
        restarting?.key !== action.key ||
        !verification ||
        expireRestartVerification(verification.issuedAt, action.now) ||
        verification.code !== action.code.trim()
      )
        break;
      verification.verified = true;
      page.step = "restart-replace";
      break;
    }
    case "publish-restart": {
      const verification = restarting?.verification;
      if (
        page.step !== "restart-replace" ||
        restarting?.key !== action.key ||
        !verification?.verified ||
        !selected ||
        !local ||
        expireRestartVerification(verification.issuedAt, action.now)
      )
        break;
      const id = `sync-copy-${restarting.key}`;
      const successor: SyncRemote = {
        id,
        sourceId: local.id,
        localCopyIds: [
          ...new Set([
            selected.id,
            selected.sourceId,
            ...(selected.localCopyIds ?? []),
            ...Object.keys(store.links).filter(
              (id) => store.links[id] === selected.id,
            ),
          ]),
        ],
        name: selected.name,
        account: selected.account,
        members: ["local"],
        key: restarting.key,
        ready: true,
      };
      store.remotes = store.remotes.filter((item) => item.id !== selected.id);
      store.remotes.push(successor);
      store.supersededCopies.push(selected.id);
      link(local, id, "idle");
      store.lastSyncedAt[local.id] = action.now;
      overview(page);
      break;
    }
    case "key-saved": {
      if (!local || !page.account || !accounts.includes(page.account)) break;
      if (page.intent === "replace") {
        if (
          canReplaceKey &&
          remote &&
          remote.pendingKey === undefined &&
          page.step === "next" &&
          page.replacementKey !== undefined
        )
          finishKeyReplacement(remote, page.replacementKey, action.outcome);
        break;
      } else if (
        page.mode === "settings" &&
        page.intent === "setup" &&
        page.step === "next" &&
        (!unavailable || unavailable.localOnly) &&
        !linkedRemote(store, local.id) &&
        !refuseUnreconciledCopy()
      ) {
        const key = store.nextKey++;
        const id = `sync-copy-${key}`;
        store.remotes.push({
          id,
          sourceId: local.id,
          name: local.name,
          account: page.account,
          members: ["local"],
          key,
          ready: false,
          upload: exampleUpload(),
        });
        link(local, id, "sending");
      } else break;
      overview(page);
      break;
    }
    case "open-account":
      break;
    case "account-settings":
      page.account ??= remote?.account ?? null;
      if (page.account && accounts.includes(page.account))
        page.step = "account-settings";
      break;
    case "review-session": {
      if (
        !page.account ||
        page.confirmation ||
        page.problem ||
        page.uncertainSession
      )
        break;
      const target = page.sessionList?.find((item) => item.id === action.id);
      const caller = page.sessionList?.find(
        (item) => item.registration === "local",
      );
      if (
        !caller ||
        !target ||
        target.registration === "local" ||
        target.account !== page.account ||
        caller.account !== page.account
      )
        break;
      delete page.sessionNotice;
      page.confirmation = {
        kind: "end-session",
        account: page.account,
        callerId: caller.id,
        target,
      };
      break;
    }
    case "refresh-sessions":
      if (
        page.account &&
        page.sessionList &&
        !page.confirmation &&
        !page.problem
      ) {
        refreshSessions(page.account);
      }
      break;
    case "close-sessions":
      if (page.confirmation || page.problem) break;
      delete page.sessionList;
      delete page.sessionNotice;
      delete page.uncertainSession;
      break;
    case "account-action":
      if (
        page.step !== "account-settings" ||
        page.sessionList ||
        page.confirmation ||
        page.problem ||
        !accounts.includes(action.email) ||
        (page.intent !== "account" && page.account !== action.email)
      )
        break;
      page.account = action.email;
      page.email = null;
      page.deleteVerified = false;
      if (action.operation === "sessions")
        page.sessionList = accountSessions(store, action.email);
      else if (action.operation === "reauthenticate")
        page.step = "reauthenticate";
      else if (action.operation === "sign-out-here") {
        store.sessions = store.sessions.filter(
          (item) =>
            item.account !== action.email || item.registration !== "local",
        );
        page.account = null;
        if (page.intent !== "account") overview(page);
      } else page.confirmation = { kind: action.operation };
      break;
    case "cancel-account-task":
      if (
        page.step === "reauthenticate" ||
        page.step === "delete-account-code"
      ) {
        page.email = null;
        page.deleteVerified = false;
        page.step = "account-settings";
      }
      break;
    case "conflicts":
      page.step = "conflicts";
      break;
    case "resolve-conflict": {
      if (
        page.step !== "conflicts" ||
        !local ||
        !remote ||
        !accounts.includes(remote.account) ||
        store.statuses[local.id] !== "conflict" ||
        page.problem
      )
        break;
      const conflicts = store.conflicts[local.id] ?? [];
      const conflict = conflicts.find(({ id }) => id === action.id);
      if (
        !conflict ||
        conflict.revision !== action.revision ||
        (action.choice === "both" && conflict.kind !== "binary")
      )
        break;
      if (action.fail) {
        page.problem = "conflict-apply";
        break;
      }
      (store.resolutions[local.id] ??= []).push({
        conflict,
        choice: action.choice,
      });
      store.conflicts[local.id] = conflicts.filter(
        ({ id }) => id !== conflict.id,
      );
      if (!store.conflicts[local.id].length)
        store.statuses[local.id] = "sending";
      break;
    }
    case "confirm":
      if (action.confirmation.kind === "delete-copy") {
        if (!deletableCopy || !accounts.includes(deletableCopy.account)) break;
        page.confirmation = {
          kind: "delete-copy",
          remoteId: deletableCopy.id,
          account: deletableCopy.account,
          verification: null,
        };
      } else page.confirmation = action.confirmation;
      page.deleteVerified = false;
      break;
    case "dismiss-confirm":
      if (page.problem === "session-expired") {
        delete page.sessionList;
        delete page.uncertainSession;
        page.account = null;
        if (page.intent !== "account") overview(page);
      }
      page.confirmation = null;
      page.deleteVerified = false;
      if (
        page.problem === "session-unconfirmed" ||
        page.problem === "caller-changed" ||
        page.problem === "session-active" ||
        page.problem === "session-expired" ||
        page.problem === "sign-out-unconfirmed" ||
        page.problem === "deletion-unconfirmed"
      )
        page.problem = null;
      break;
    case "accept-confirm": {
      const confirmation = page.confirmation;
      if (!confirmation || page.problem === "deletion-unconfirmed") break;
      page.confirmation = null;
      switch (confirmation.kind) {
        case "use-local":
          if (
            page.mode === "settings" &&
            page.step === "overview" &&
            unavailable &&
            !remote
          )
            unavailable.localOnly = true;
          break;
        case "stop":
          if (
            local &&
            remote &&
            store.links[local.id] === remote.id &&
            accounts.includes(remote.account)
          ) {
            delete store.links[local.id];
            delete store.statuses[local.id];
            clearSyncHistory(local.id);
          }
          break;
        case "delete-copy":
          if (!matchesCopyDeletion) break;
          if (confirmation.verification !== "verified") {
            confirmation.verification ??= { code: freshCopyCode() };
            page.confirmation = confirmation;
            break;
          }
          if (action.unconfirmed) {
            page.problem = "deletion-unconfirmed";
            confirmation.verification = null;
            page.confirmation = confirmation;
            break;
          }
          removeRemote(confirmation.remoteId);
          overview(page);
          break;
        case "sign-out":
        case "delete-account":
          if (!page.account || !accounts.includes(page.account)) break;
          if (confirmation.kind === "sign-out" && action.unconfirmed) {
            page.problem = "sign-out-unconfirmed";
            break;
          }
          if (confirmation.kind === "delete-account") {
            if (page.step !== "account-settings") break;
            if (!page.deleteVerified) {
              page.step = "delete-account-code";
              break;
            }
            if (action.unconfirmed) {
              page.problem = "deletion-unconfirmed";
              page.confirmation = confirmation;
              page.deleteVerified = false;
              break;
            }
          }
          store.sessions = store.sessions.filter(
            (item) => item.account !== page.account,
          );
          if (confirmation.kind === "delete-account") {
            store.registered = store.registered.filter(
              (address) => address !== page.account,
            );
            page.deletedAccount = page.account;
            for (const item of store.remotes.filter(
              (item) => item.account === page.account,
            )) {
              for (const [localId, remoteId] of Object.entries(store.links)) {
                if (remoteId !== item.id) continue;
                store.unavailableBindings[localId] = {
                  cause: "account-deleted",
                  previous: item,
                  lastSyncedAt: store.lastSyncedAt[localId],
                  localOnly: false,
                };
              }
              removeRemote(item.id);
            }
          }
          if (page.intent === "account") {
            page.account = null;
            page.email = null;
            page.deleteVerified = false;
            break;
          }
          page.account = null;
          overview(page);
          if (page.mode !== "settings" && !signedInAccounts(store).length)
            page.step = "sign-in";
          break;
        case "end-session": {
          const { account, callerId, target } = confirmation;
          if (!page.sessionList || page.account !== account) break;
          const current = accountSessions(store, account);
          page.sessionList = current;
          delete page.sessionNotice;
          if (
            !current.some(
              (item) => item.registration === "local" && item.id === callerId,
            )
          ) {
            page.problem = current.length
              ? "caller-changed"
              : "session-expired";
            break;
          }
          if (
            !current.some(
              (item) => item.registration !== "local" && item.id === target.id,
            )
          ) {
            page.sessionNotice = "changed";
            break;
          }
          if (confirmation.result !== "still-active") {
            store.sessions = store.sessions.filter(
              (item) => item.account !== account || item.id !== target.id,
            );
          }
          if (action.unconfirmed || confirmation.result === "unconfirmed") {
            page.uncertainSession = target.id;
            page.sessionList = [];
            page.problem = "session-unconfirmed";
          } else if (
            confirmation.result === "lost-reply" ||
            confirmation.result === "still-active"
          ) {
            page.uncertainSession = target.id;
            refreshSessions(account);
          } else {
            page.sessionList = accountSessions(store, account);
            page.sessionNotice = "ended";
          }
          break;
        }
      }
      break;
    }
    case "cancel-setup":
      if (page.intent === "account") {
        page.email = null;
        page.step = "account-settings";
      } else overview(page);
      break;
    case "back":
      switch (page.step) {
        case "verify":
          page.step = "sign-in";
          break;
        case "create-account":
          page.step = "verify";
          break;
        case "reauthenticate":
        case "delete-account-code":
          page.email = null;
          page.step = "account-settings";
          break;
        case "pair":
          finishPairing("cancelled");
          page.approvalDevice = false;
          break;
        case "location":
          page.step = local ? "reconnect-copy" : "next";
          page.approvalDevice = false;
          break;
        case "use-key":
        case "download-paused":
        case "reconnect-copy":
        case "recovery-options":
          page.step = "next";
          page.approvalDevice = false;
          break;
        case "restart-confirm":
          page.step = "recovery-options";
          break;
        case "restart-key":
          delete page.restart;
          page.step = "restart-confirm";
          break;
        case "match-copy":
          page.step = "account";
          break;
        case "next":
          if (page.mode === "bring" && page.downloadFromManagement) {
            page.mode = "manage";
            page.downloadFromManagement = false;
          } else if (page.mode === "settings" && page.intent === "reconnect")
            page.step = "match-copy";
          else if (page.mode === "settings" && page.intent === "setup")
            page.step = "account";
          else overview(page);
          break;
        case "sign-in":
          if (page.intent === "account") {
            page.email = null;
            page.step = "account-settings";
          } else if (
            page.mode === "settings" &&
            page.intent !== "resume" &&
            accounts.length
          )
            page.step = "account";
          else overview(page);
          break;
        default:
          overview(page);
      }
      break;
  }
}
