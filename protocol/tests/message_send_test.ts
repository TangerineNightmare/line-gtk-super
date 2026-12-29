import { assertEquals, assertRejects } from "@std/assert";
import { BaseClient, InternalError } from "@evex/linejs/base";
import type { Client } from "@evex/linejs";
import {
  encryptsFirst,
  guardTextSession,
  isDefiniteSendRejection,
  isE2EEUnsupported,
  sendText,
  sendTextSafely,
} from "../src/message_send.ts";

const rejection = (code: string | number) =>
  new InternalError("RequestError", "fixture rejection", { code });

for (
  const error of [
    new DOMException("accepted, then timed out", "TimeoutError"),
    new Error("connection reset after commit"),
    new Error("LINE_HTTP_503"),
    new Error("E2EE_RETRY_ENCRYPT"),
    new InternalError("OtherError", "not a decoded rejection", { code: 82 }),
    rejection("SYSTEM_ERROR"),
    rejection("DUPLICATED"),
  ]
) {
  Deno.test(`ambiguous send ${error.name}:${error.message} never falls back`, async () => {
    let sends = 0;
    const result = await sendTextSafely({
      check: () => {},
      prepare: (encrypted) => Promise.resolve(encrypted),
      sending: () => {},
      submit: () => {
        sends++;
        return Promise.reject(error);
      },
    });
    assertEquals(result, { state: "unknown", error: "send_outcome_unknown" });
    assertEquals(sends, 1);
  });
}

for (const code of [82, "82", "E2EE_RETRY_ENCRYPT"]) {
  Deno.test(`decoded encryption rejection ${code} permits exactly one encrypted send`, async () => {
    const attempts: boolean[] = [];
    const result = await sendTextSafely({
      check: () => {},
      prepare: (encrypted) => Promise.resolve(encrypted),
      sending: () => {},
      submit: (encrypted) => {
        attempts.push(encrypted);
        return attempts.length === 1
          ? Promise.reject(rejection(code))
          : Promise.resolve({
            id: 9007199254740993123n,
            createdTime: 1700000000000n,
            contentType: "NONE",
          });
      },
    });
    assertEquals(attempts, [false, true]);
    assertEquals(result.state, "succeeded");
    assertEquals(result.sent?.id, "9007199254740993123");
    assertEquals(
      JSON.parse(JSON.stringify(result)).sent.createdTime,
      1700000000000,
    );
  });
}

Deno.test("encrypted timeout does not try the high-level chat route or resend plaintext", async () => {
  let sends = 0;
  const result = await sendTextSafely({
    check: () => {},
    prepare: (encrypted) => Promise.resolve(encrypted),
    sending: () => {},
    submit: () =>
      Promise.reject(++sends === 1 ? rejection(82) : new Error("timeout")),
  });
  assertEquals(result.state, "unknown");
  assertEquals(sends, 2);
});

Deno.test("session change while preparing or between rejected attempts prevents submission", async () => {
  for (const changeAt of ["prepare", "fallback"]) {
    let current = true;
    let sends = 0;
    const result = await sendTextSafely({
      check: () => {
        if (!current) throw new Error("session_changed");
      },
      prepare: () => {
        if (changeAt === "prepare") current = false;
        return Promise.resolve();
      },
      sending: () => {},
      submit: () => {
        sends++;
        current = false;
        return Promise.reject(rejection(82));
      },
    });
    assertEquals(result, { state: "failed", error: "session_changed" });
    assertEquals(sends, changeAt === "prepare" ? 0 : 1);
  }
});

Deno.test("preparation failure is definite; missing, unsafe or malformed server IDs are unknown", async () => {
  let sends = 0;
  const result = await sendTextSafely({
    check: () => {},
    prepare: () => Promise.reject(new Error("keys unavailable")),
    sending: () => {},
    submit: () => {
      sends++;
      return Promise.resolve();
    },
  });
  assertEquals(result.state, "failed");
  assertEquals(sends, 0);
  for (
    const id of [undefined, Number.MAX_SAFE_INTEGER + 1, "pending-1", {}, 0]
  ) {
    const result = await sendTextSafely({
      check: () => {},
      prepare: () => Promise.resolve(),
      sending: () => {},
      submit: () => Promise.resolve({ id }),
    });
    assertEquals(result.state, "unknown");
  }
});

Deno.test("only known decoded rejections are definite and group key repair is bounded", async () => {
  assertEquals(isDefiniteSendRejection(rejection("NOT_A_MEMBER")), true);
  assertEquals(isDefiniteSendRejection(rejection("SYSTEM_ERROR")), false);
  assertEquals(
    isDefiniteSendRejection({ data: { code: "NOT_A_MEMBER" } }),
    false,
  );
  let sends = 0;
  let repairs = 0;
  const result = await sendTextSafely({
    check: () => {},
    prepare: (encrypted) => Promise.resolve(encrypted),
    sending: () => {},
    submit: () => Promise.reject(rejection(++sends === 1 ? 82 : 99)),
    repairGroupKey: () => {
      repairs++;
      return Promise.resolve();
    },
  });
  assertEquals(result.state, "failed");
  assertEquals(sends, 3);
  assertEquals(repairs, 1);
});

Deno.test("session fetch gate survives a concurrent download wrapper and its restore", async () => {
  let current = true;
  let calls = 0;
  const base = new BaseClient({
    device: "DESKTOPWIN",
    fetch: () => {
      calls++;
      return Promise.resolve(new Response("fixture"));
    },
  });
  const client = { base } as Client;
  const beforeSend = base.fetch;
  // A download started before the first send and will later restore this fetch.
  const mutable = base as unknown as { fetch: typeof base.fetch };
  mutable.fetch = (...args) => beforeSend(...args);
  guardTextSession(client, () => current);
  await (await base.fetch("https://example.invalid")).body?.cancel();
  mutable.fetch = beforeSend;
  current = false;
  await assertRejects(
    () => base.fetch("https://example.invalid"),
    Error,
    "session_changed",
  );
  current = true;
  // A second download starts after the gate is already installed.
  const guarded = base.fetch;
  mutable.fetch = (...args) => guarded(...args);
  await (await base.fetch("https://example.invalid")).body?.cancel();
  mutable.fetch = guarded;
  current = false;
  await assertRejects(
    () => base.fetch("https://example.invalid"),
    Error,
    "session_changed",
  );
  assertEquals(calls, 2);
});

Deno.test("users and groups are sealed from the first attempt", async () => {
  const attempts: boolean[] = [];
  const result = await sendTextSafely({
    check: () => {},
    encryptFirst: true,
    prepare: (encrypted) => Promise.resolve(encrypted),
    sending: () => {},
    submit: (encrypted) => {
      attempts.push(encrypted);
      return Promise.resolve({ id: "9007199254740993123" });
    },
  });
  assertEquals(attempts, [true]);
  assertEquals(result.state, "succeeded");
});

Deno.test("a peer without Letter Sealing gets plain text, decided before sending", async () => {
  const prepared: boolean[] = [];
  const attempts: boolean[] = [];
  const result = await sendTextSafely({
    check: () => {},
    chatMid: "u-peer",
    encryptFirst: true,
    prepare: (encrypted) => {
      prepared.push(encrypted);
      return encrypted
        ? Promise.reject(new InternalError("Not support E2EE", "u-peer"))
        : Promise.resolve(encrypted);
    },
    sending: () => {},
    submit: (encrypted) => {
      attempts.push(encrypted);
      return Promise.resolve({ id: "9007199254740993123" });
    },
  });
  assertEquals(prepared, [true, false]);
  assertEquals(attempts, [false]);
  assertEquals(result.state, "succeeded");
});

for (const code of [98, "98", "E2EE_RETRY_PLAIN"]) {
  Deno.test(`decoded plain rejection ${code} permits exactly one plain send`, async () => {
    const attempts: boolean[] = [];
    const result = await sendTextSafely({
      check: () => {},
      encryptFirst: true,
      prepare: (encrypted) => Promise.resolve(encrypted),
      sending: () => {},
      submit: (encrypted) => {
        attempts.push(encrypted);
        return attempts.length === 1
          ? Promise.reject(rejection(code))
          : Promise.reject(rejection(code));
      },
    });
    assertEquals(attempts, [true, false]);
    assertEquals(result.state, "failed");
  });
}

Deno.test("missing own keys never fall back to plain text", async () => {
  let sends = 0;
  const result = await sendTextSafely({
    check: () => {},
    encryptFirst: true,
    prepare: (encrypted) =>
      encrypted
        ? Promise.reject(new InternalError("NoE2EEKey", "import keys"))
        : Promise.resolve(encrypted),
    sending: () => {},
    submit: () => {
      sends++;
      return Promise.resolve({ id: "1" });
    },
  });
  assertEquals(result.state, "failed");
  assertEquals(sends, 0);
});

Deno.test("a sealed send that times out is never resent in plain", async () => {
  const attempts: boolean[] = [];
  const result = await sendTextSafely({
    check: () => {},
    encryptFirst: true,
    prepare: (encrypted) => Promise.resolve(encrypted),
    sending: () => {},
    submit: (encrypted) => {
      attempts.push(encrypted);
      return Promise.reject(new DOMException("late", "TimeoutError"));
    },
  });
  assertEquals(attempts, [true]);
  assertEquals(result.state, "unknown");
});

for (
  const [name, chatMid, unsupportedMid] of [
    ["a group whose key creator has no Letter Sealing", "c-group", "u-creator"],
    ["a group reported as having no Letter Sealing", "c-group", "c-group"],
    ["a user chat when another mid has no Letter Sealing", "u-peer", "u-other"],
    ["a send that does not name its chat", undefined, "u-peer"],
  ] as const
) {
  Deno.test(`${name} never falls back to plain text`, async () => {
    const prepared: boolean[] = [];
    let sends = 0;
    const result = await sendTextSafely({
      check: () => {},
      chatMid,
      encryptFirst: true,
      prepare: (encrypted) => {
        prepared.push(encrypted);
        return encrypted
          ? Promise.reject(
            new InternalError("Not support E2EE", unsupportedMid),
          )
          : Promise.resolve(encrypted);
      },
      sending: () => {},
      submit: () => {
        sends++;
        return Promise.resolve({ id: "1" });
      },
    });
    assertEquals(prepared, [true]);
    assertEquals(sends, 0);
    assertEquals(result.state, "failed");
  });
}

Deno.test("only a user chat named by the negotiation counts as unsupported", () => {
  const error = (mid: string) => new InternalError("Not support E2EE", mid);
  assertEquals(isE2EEUnsupported(error("u-peer"), "u-peer"), true);
  assertEquals(isE2EEUnsupported(error("u-creator"), "c-group"), false);
  assertEquals(isE2EEUnsupported(error("c-group"), "c-group"), false);
  assertEquals(isE2EEUnsupported(error("u-other"), "u-peer"), false);
  assertEquals(
    isE2EEUnsupported(new InternalError("NoE2EEKey", "u-peer"), "u-peer"),
    false,
  );
});

Deno.test("users and groups are sealed first; other chats keep plain-first", () => {
  assertEquals(encryptsFirst("u0123456789abcdef0123456789abcdef"), true);
  assertEquals(encryptsFirst("c0123456789abcdef0123456789abcdef"), true);
  assertEquals(encryptsFirst("r0123456789abcdef0123456789abcdef"), false);
  assertEquals(encryptsFirst("s0123456789abcdef0123456789abcdef"), false);
  assertEquals(encryptsFirst(""), false);
});

function adapterFixture(
  encrypt: (chatMid: string) => Promise<Buffer[]>,
) {
  const encrypted: string[] = [];
  const sent: boolean[] = [];
  const client = {
    base: {
      e2ee: {
        encryptE2EEMessage: (chatMid: string) => {
          encrypted.push(chatMid);
          return encrypt(chatMid);
        },
      },
      getReqseq: () => Promise.resolve(1),
      talk: { protocolType: 4, requestPath: "/S4" },
      request: {
        request: (args: unknown) => {
          // A sealed message carries no plain text.
          sent.push(!JSON.stringify(args).includes("hello"));
          return Promise.resolve({ id: "1" });
        },
      },
    },
  } as unknown as Client;
  return { client, encrypted, sent };
}

for (
  const [chatMid, sealed] of [
    ["u0123", true],
    ["c0123", true],
    ["r0123", false],
  ] as const
) {
  Deno.test(`sendText to ${chatMid[0]} chats ${sealed ? "seals first" : "starts plain"}`, async () => {
    const f = adapterFixture(() => Promise.resolve([Buffer.from("encrypted")]));
    const result = await sendText(
      f.client,
      { chatMid, text: "hello", contentMetadata: {} },
      () => {},
      () => {},
    );
    assertEquals(result.state, "succeeded");
    assertEquals(f.encrypted, sealed ? [chatMid] : []);
    assertEquals(f.sent, [sealed]);
  });
}

Deno.test("sendText to a group fails closed when its key creator has no Letter Sealing", async () => {
  const f = adapterFixture(() =>
    Promise.reject(new InternalError("Not support E2EE", "u-creator"))
  );
  const result = await sendText(
    f.client,
    { chatMid: "c0123", text: "hello", contentMetadata: {} },
    () => {},
    () => {},
  );
  assertEquals(result.state, "failed");
  assertEquals(f.sent, []);
});

Deno.test("sendText to a user without Letter Sealing sends plain once", async () => {
  const f = adapterFixture((mid) =>
    Promise.reject(new InternalError("Not support E2EE", mid))
  );
  const result = await sendText(
    f.client,
    { chatMid: "u0123", text: "hello", contentMetadata: {} },
    () => {},
    () => {},
  );
  assertEquals(result.state, "succeeded");
  assertEquals(f.sent, [false]);
});
