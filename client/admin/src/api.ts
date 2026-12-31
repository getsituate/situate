export interface Session {
  expiresIn: number;
}

export interface ReportToken {
  id: string;
  createdAt: number;
  expiresAt: number;
}

export interface CreatedToken {
  id: string;
  secret: string;
}

export type TokenAction =
  | { action: "listTokens" }
  | { action: "createToken" }
  | { action: "revokeToken"; id: string };

export interface Page<T> {
  items: T[];
  next: string | null;
}

export interface ReportSummary {
  id: string;
  receivedAt: number;
  appVersion: string;
  platform: string;
}

export interface DiagnosticEvent {
  occurredAt: number;
  event: string;
  level: string;
  category: string;
  action?: string;
  component?: string;
  outcome?: string;
  code?: string;
  errorType?: string;
  scriptLine?: number;
  scriptColumn?: number;
  durationMs?: number;
  httpStatus?: number;
  stage?: string;
}

export interface Incident {
  occurredAt: number;
  source: string;
  code: string;
  count: number;
  appVersion: string;
  events: DiagnosticEvent[];
}

export interface Details {
  appVersion: string;
  platform: string;
  platformVersion: string;
  architecture: string;
  events: DiagnosticEvent[];
  incidents: Incident[];
}

export interface ReportDetail {
  id: string;
  receivedAt: number;
  description: string;
  details: Details;
}

export interface AccountSummary {
  id: string;
  maskedEmail: string;
}

export interface AccountDetail {
  id: string;
  email: string;
  devices: number;
  sessions: number;
  activeCopies: number;
  usedBytes: number;
  stagedBytes: number;
  limitBytes: number;
}

export class ApiError extends Error {
  constructor(
    readonly status: number,
    readonly retryAfter: number | null = null,
  ) {
    super(`HTTP ${status}`);
  }
}

async function request(
  action: string,
  body: object,
  onHeaders?: (headers: Headers) => void,
  signal?: AbortSignal,
): Promise<Response> {
  const response = await fetch(`/api/${action}`, {
    method: "POST",
    mode: "same-origin",
    credentials: "same-origin",
    redirect: "error",
    cache: "no-store",
    headers: {
      "Content-Type": "application/json",
      "X-Situate-CSRF": "1",
    },
    body: JSON.stringify(body),
    signal,
  });
  onHeaders?.(response.headers);
  if (!response.ok) {
    const retry = response.headers.get("Retry-After");
    throw new ApiError(
      response.status,
      retry && /^\d{1,8}$/.test(retry) ? Number(retry) : null,
    );
  }
  return response;
}

async function post<T>(action: string, body: object): Promise<T> {
  const response = await request(action, body);
  return response.json();
}

export const api = {
  code: (email: string) => post<{ challengeId: string }>("code", { email }),
  verify: (challengeId: string, code: string, previousChallengeId?: string) =>
    post<Session>("verify", { challengeId, code, previousChallengeId }),
  async session(onHeaders?: (headers: Headers) => void): Promise<Session> {
    const response = await request("session", {}, onHeaders);
    const session: Session = await response.json();
    if (!Number.isFinite(session?.expiresIn) || session.expiresIn <= 0)
      throw new TypeError("Invalid session lifetime");
    return session;
  },
  async tokens(
    action: TokenAction,
  ): Promise<{ tokens: ReportToken[]; created?: CreatedToken }> {
    const response = await request(
      "session",
      action,
      undefined,
      AbortSignal.timeout(15000),
    );
    return response.json();
  },
  async logout() {
    await request("logout", {});
  },
  reports: (after?: string | null) =>
    post<Page<ReportSummary>>("reports", { after }),
  report: (id: string) => post<ReportDetail>("report", { id }),
  accounts: (after?: string | null) =>
    post<Page<AccountSummary>>("accounts", { after }),
  account: (query: string) => post<AccountDetail>("account", { query }),
};
