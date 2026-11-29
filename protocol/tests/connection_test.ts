import { assert, assertEquals, assertRejects } from "@std/assert";
import {
  createLineFetch,
  failureKind,
  legyEncrypted,
  persistRefreshedTokens,
  resetLegyGatewayForTests,
  RESTORE_BACKOFF_MS,
  restoreWithRetry,
} from "../src/connection.ts";

Deno.test("only explicit auth failures invalidate a session", () => {
  assertEquals(
    failureKind({ data: { code: "NOT_AUTHORIZED_DEVICE" } }),
    "auth",
  );
  assertEquals(failureKind(new Error("V3_TOKEN_CLIENT_LOGGED_OUT")), "auth");
  assertEquals(failureKind(new TypeError("fetch failed")), "network");
  assertEquals(
    failureKind(new DOMException("expired", "TimeoutError")),
    "network",
  );
  assertEquals(failureKind(new Error("LINE_HTTP_503")), "server");
  assertEquals(failureKind(new Error("LINE_HTTP_429")), "server");
  assertEquals(failureKind(new Error("LINE_HTTP_403")), "protocol");
  assertEquals(failureKind(new TypeError("cannot read property")), "protocol");
});

Deno.test("session restore retries transient failures with bounded backoff", async () => {
  let calls = 0;
  const waits: number[] = [];
  const attempts: number[] = [];
  const result = await restoreWithRetry(
    () => {
      if (++calls < 4) throw new Error("LINE_HTTP_503");
      return Promise.resolve("restored");
    },
    (n) => attempts.push(n),
    (ms) => {
      waits.push(ms);
      return Promise.resolve();
    },
  );
  assertEquals(result, "restored");
  assertEquals(waits, [1000, 2000, 4000]);
  assertEquals(attempts, [1, 2, 3]);
  calls = 0;
  await assertRejects(() =>
    restoreWithRetry(
      () => {
        calls++;
        throw new Error("fetch failed");
      },
      () => {},
      () => Promise.resolve(),
    )
  );
  assertEquals(calls, RESTORE_BACKOFF_MS.length + 1);
});

Deno.test("refreshed tokens are saved once while the client is active", async () => {
  const listeners: ((token: string) => void)[] = [];
  const client = {
    base: {
      authToken: "old",
      on: (_event: "update:authtoken", listener: (token: string) => void) =>
        listeners.push(listener),
    },
  };
  let active = true;
  const saved: string[] = [];
  persistRefreshedTokens(client, () => active, (token) => {
    saved.push(token);
    return Promise.resolve();
  });
  for (const token of ["old", "new", "new", " ", "newer"]) {
    listeners[0](token);
  }
  await new Promise((resolve) => setTimeout(resolve, 0));
  active = false;
  listeners[0]("after-logout");
  await new Promise((resolve) => setTimeout(resolve, 0));
  assertEquals(saved, ["new", "newer"]);
});

Deno.test("auth and protocol errors are never retried", async () => {
  for (const message of ["LOGGED_OUT", "API method not capable"]) {
    let calls = 0;
    await assertRejects(() =>
      restoreWithRetry(() => {
        calls++;
        throw new Error(message);
      }, () => {
        throw new Error("unexpected retry");
      })
    );
    assertEquals(calls, 1);
  }
});

Deno.test("HTTP failures are classified without replaying POST requests", async () => {
  let calls = 0;
  const fetcher = createLineFetch(1000, () => {
    calls++;
    return Promise.resolve(new Response("unavailable", { status: 503 }));
  });
  await assertRejects(
    () => fetcher(new Request("https://example.invalid", { method: "POST" })),
    Error,
    "LINE_HTTP_503",
  );
  assertEquals(calls, 1);
});

Deno.test("LINE requests have a deadline and retain caller cancellation", async () => {
  const fetcher = createLineFetch(
    5,
    (_input, init) =>
      new Promise((_resolve, reject) => {
        const signal = init!.signal!;
        if (signal.aborted) reject(signal.reason);
        else {signal.addEventListener("abort", () => reject(signal.reason), {
            once: true,
          });}
      }),
  );
  await assertRejects(
    () => fetcher(new Request("https://example.invalid")),
    DOMException,
  );
  const controller = new AbortController();
  controller.abort();
  await assertRejects(
    () =>
      fetcher(
        new Request("https://example.invalid", { signal: controller.signal }),
      ),
    DOMException,
  );
});

Deno.test("OBS uploads outlive the normal exchange deadline", async () => {
  const abortedAt: number[] = [];
  const fetcher = createLineFetch(
    50,
    (_input, init) =>
      new Promise((_resolve, reject) => {
        const signal = init!.signal!;
        const started = Date.now();
        signal.addEventListener(
          "abort",
          () => {
            abortedAt.push(Date.now() - started);
            reject(signal.reason);
          },
          { once: true },
        );
      }),
    undefined,
    400,
  );
  const upload = fetcher(
    new Request("https://obs.line-apps.com/r/talk/m/reqseq", {
      method: "POST",
      body: new Blob([new Uint8Array(64)]),
    }),
  );
  const plain = fetcher(new Request("https://legy.line-apps.com/api/v1/x"));
  await assertRejects(() => plain, DOMException);
  // The plain request gave up at ~50ms; the upload keeps going past that.
  assertEquals(abortedAt.length, 1);
  assert(abortedAt[0] < 200);
  await assertRejects(() => upload, DOMException);
  assertEquals(abortedAt.length, 2);
  assert(abortedAt[1] >= 350);
});

Deno.test("replacing a login cancels a pending session request", async () => {
  const controller = new AbortController();
  const fetcher = createLineFetch(1000, (_input, init) => {
    return new Promise((_resolve, reject) => {
      init!.signal!.addEventListener(
        "abort",
        () => reject(init!.signal!.reason),
        { once: true },
      );
    });
  }, controller.signal);
  const pending = fetcher(new Request("https://example.invalid"));
  controller.abort();
  await assertRejects(() => pending, DOMException);
});

Deno.test("LEGY transport defaults to plain and parses explicit modes", () => {
  assertEquals(legyEncrypted(undefined), false);
  assertEquals(legyEncrypted(""), false);
  assertEquals(legyEncrypted(" AUTO "), "auto");
  assertEquals(legyEncrypted("true"), true);
  assertEquals(legyEncrypted("false"), false);
  assertEquals(legyEncrypted("yes"), false);
});

Deno.test("an encrypted gateway outage switches this run to plain LEGY", async () => {
  resetLegyGatewayForTests();
  try {
    assertEquals(legyEncrypted("auto"), "auto");
    const outage = createLineFetch(1000, () =>
      Promise.resolve(
        new Response(null, { status: 404, headers: { server: "legy" } }),
      ));
    const error = await assertRejects(() =>
      outage(new Request("https://gf.line.naver.jp/enc", { method: "POST" }))
    );
    assertEquals(failureKind(error), "server");
    assertEquals(legyEncrypted("auto"), false);
    assertEquals(legyEncrypted("true"), false);
  } finally {
    resetLegyGatewayForTests();
  }
});

Deno.test("other 404s do not count as a gateway outage", async () => {
  resetLegyGatewayForTests();
  const fetcher = createLineFetch(1000, () =>
    Promise.resolve(
      new Response("missing", { status: 404, headers: { server: "legy" } }),
    ));
  await assertRejects(() =>
    fetcher(new Request("https://gf.line.naver.jp/enc", { method: "POST" }))
  );
  const plain = createLineFetch(
    1000,
    () => Promise.resolve(new Response(null, { status: 404 })),
  );
  await assertRejects(() =>
    plain(new Request("https://legy.line-apps.com/S4", { method: "POST" }))
  );
  assertEquals(legyEncrypted("auto"), "auto");
});
