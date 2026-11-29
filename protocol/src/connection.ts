/** Recovery policy for LINE connections. Never replay message sends. */
export type FailureKind = "auth" | "network" | "server" | "protocol";

export function failureKind(error: unknown): FailureKind {
  const e = error as {
    name?: string;
    message?: string;
    code?: unknown;
    data?: { code?: unknown };
  } | null;
  const message = [
    e?.name,
    e?.message,
    e?.code,
    e?.data?.code,
    typeof error === "string" ? error : "",
  ].join(" ");
  // Only explicit LINE authentication failures invalidate a saved token.
  // An HTTP 403, DNS failure, or a generic TypeError does not prove logout.
  if (
    /\b(NOT_AUTHORIZED(?:_DEVICE)?|V3_TOKEN_CLIENT_LOGGED_OUT|LOGGED_OUT|AUTHENTICATION_FAILED|AUTHENTICATION_ERROR)\b/
      .test(message)
  ) {
    return "auth";
  }
  if (/LINE_HTTP_(?:408|429|5\d\d)\b/.test(message)) return "server";
  if (
    /\b(?:TimeoutError|NetworkError|ConnectionRefused|ConnectionReset|ConnectionAborted|NotConnected)\b|fetch failed|failed to fetch|error sending request|dns|connection (?:reset|refused|closed)|network (?:unreachable|error)|timed? out|unexpected eof/i
      .test(message)
  ) {
    return "network";
  }
  return "protocol";
}

/**
 * OBS carries whole files before the response headers arrive, so the plain
 * exchange deadline aborts large or slow uploads. Allow a much longer one for
 * uploads only; every other LINE request keeps the short deadline.
 */
const OBS_UPLOAD_TIMEOUT_MS = 20 * 60_000;

function isObsUpload(request: Request): boolean {
  return request.method === "POST" &&
    request.url.startsWith("https://obs.line-apps.com/");
}

export type LegyEncrypted = boolean | "auto";

/**
 * linejs `legy.encrypted` for every LINE client. Defaults to plain `/S4` and
 * `/SYNC4` on legy.line-apps.com: since 2026-11-18 LINE's encrypted gateway
 * (`gf.line.naver.jp/enc`) answers every request with an empty 404
 * (evex-dev/linejs#280). Set LINE_GTK_LEGY_ENCRYPTED=auto once it recovers.
 */
export function legyEncrypted(
  raw = Deno.env.get("LINE_GTK_LEGY_ENCRYPTED"),
): LegyEncrypted {
  if (legyGatewayDown) return false;
  const value = raw?.trim().toLowerCase() || "false";
  if (value === "auto") return "auto";
  if (value === "true") return true;
  if (value === "false") return false;
  console.error(
    `[legy] Ignoring invalid LINE_GTK_LEGY_ENCRYPTED="${raw}"; using false`,
  );
  return false;
}

/** Set once the encrypted gateway shows its outage response in this run. */
let legyGatewayDown = false;

export function resetLegyGatewayForTests() {
  legyGatewayDown = false;
}

/**
 * The encrypted gateway's outage answer: an empty 404 from the `legy` server.
 * Such a request never reached LINE Talk, so trying again on plain LEGY is
 * safe even for a non-idempotent call.
 */
async function isLegyGatewayOutage(
  request: Request,
  response: Response,
): Promise<boolean> {
  if (response.status !== 404) return false;
  const url = new URL(request.url);
  if (url.hostname !== "gf.line.naver.jp" || !url.pathname.startsWith("/enc")) {
    return false;
  }
  if ((response.headers.get("server") ?? "").toLowerCase() !== "legy") {
    return false;
  }
  return (await response.clone().arrayBuffer()).byteLength === 0;
}

/** Bound each HTTP exchange, without retrying non-idempotent LINE operations. */
export function createLineFetch(
  timeoutMs = 25_000,
  fetcher = globalThis.fetch,
  sessionSignal?: AbortSignal,
  uploadTimeoutMs = OBS_UPLOAD_TIMEOUT_MS,
) {
  return async (request: Request): Promise<Response> => {
    const signal = AbortSignal.any([
      request.signal,
      AbortSignal.timeout(
        isObsUpload(request) ? Math.max(timeoutMs, uploadTimeoutMs) : timeoutMs,
      ),
      ...(sessionSignal ? [sessionSignal] : []),
    ]);
    const response = await fetcher(request, { signal });
    if (!legyGatewayDown && await isLegyGatewayOutage(request, response)) {
      legyGatewayDown = true;
      await response.body?.cancel();
      console.warn("[legy] encrypted gateway unavailable; using plain LEGY");
      // Classified as a server failure, so session restore retries with a new
      // client, which then picks plain LEGY.
      throw new Error("LINE_HTTP_503 legy_gateway_unavailable");
    }
    if (!response.ok) {
      await response.body?.cancel();
      throw new Error(`LINE_HTTP_${response.status}`);
    }
    return response;
  };
}

/**
 * Waits between session restore attempts. Covers about a minute of outage
 * (Wi-Fi rejoining after resume, a short gateway blip) before asking the user.
 */
export const RESTORE_BACKOFF_MS = [1_000, 2_000, 4_000, 10_000, 20_000, 30_000];

/** Retry session restoration only, with a bounded backoff. */
export async function restoreWithRetry<T>(
  restore: () => Promise<T>,
  reconnecting: (attempt: number) => void,
  sleep = (ms: number) =>
    new Promise<void>((resolve) => setTimeout(resolve, ms)),
): Promise<T> {
  for (let attempt = 0;; attempt++) {
    try {
      return await restore();
    } catch (error) {
      const kind = failureKind(error);
      if (
        attempt >= RESTORE_BACKOFF_MS.length ||
        (kind !== "network" && kind !== "server")
      ) {
        throw error;
      }
      reconnecting(attempt + 1);
      await sleep(RESTORE_BACKOFF_MS[attempt]);
    }
  }
}

type TokenSource = {
  base: {
    authToken?: string;
    on(event: "update:authtoken", listener: (token: string) => void): unknown;
  };
};

/**
 * linejs refreshes V3 access tokens while running and announces them with
 * `update:authtoken`. Save each new token so the next start restores with it.
 */
export function persistRefreshedTokens(
  client: TokenSource,
  isActive: () => boolean,
  save: (token: string) => Promise<void>,
): void {
  let last = client.base.authToken?.trim() ?? "";
  let queue = Promise.resolve();
  client.base.on("update:authtoken", (raw) => {
    const token = typeof raw === "string" ? raw.trim() : "";
    if (!token || token === last || !isActive()) return;
    last = token;
    queue = queue.then(() => isActive() ? save(token) : undefined).catch(
      (error) => console.error("[auth] could not save refreshed token", error),
    );
  });
}
