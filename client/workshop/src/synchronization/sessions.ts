import copy from "../localization/en.synchronization.json" with { type: "json" };

export type Session = {
  id: number;
  account: string;
  registration: string;
  hostname: string;
  ordinal: number;
};

export type SessionStore = {
  sessions: Session[];
  nextSession: number;
};

export function sessionLabel(items: Session[], item: Session) {
  const matches = items.filter((other) => other.hostname === item.hostname);
  if (matches.length < 2) return item.hostname;
  return copy.sessionLabel
    .replace("{device}", item.hostname)
    .replace("{number}", String(item.ordinal));
}

export function signedInAccounts(store: SessionStore) {
  return store.sessions
    .filter((session) => session.registration === "local")
    .map((session) => session.account);
}

export function signInDevice(
  store: SessionStore,
  account: string,
  registration: string,
  hostname: string,
) {
  const previous = store.sessions.findIndex(
    (session) =>
      session.account === account && session.registration === registration,
  );
  const sameName = store.sessions.filter(
    (item) => item.account === account && item.hostname === hostname,
  );
  const ordinal = Math.max(0, ...sameName.map((item) => item.ordinal)) + 1;
  const session = {
    id: store.nextSession++,
    account,
    registration,
    hostname,
    ordinal,
  };
  if (previous < 0) store.sessions.push(session);
  else store.sessions[previous] = session;
}

export function accountSessions(store: SessionStore, account: string) {
  const sessions = store.sessions.filter(
    (session) => session.account === account,
  );
  if (!sessions.some((session) => session.registration === "local")) return [];
  return sessions;
}

export function approver(
  store: SessionStore,
  workspace: { account: string; members: string[] },
) {
  return accountSessions(store, workspace.account).find(
    (session) =>
      session.registration !== "local" &&
      workspace.members.includes(session.registration),
  );
}
