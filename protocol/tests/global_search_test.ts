import { assertEquals, assertRejects, assertThrows } from "@std/assert";
import {
  createGlobalSearch,
  GLOBAL_HITS_PER_CHAT,
  GLOBAL_MAX_CHATS,
  GLOBAL_PAGE_SIZE,
  globalSearchChats,
  pageChatHits,
} from "../src/global_search.ts";

type Json = Record<string, unknown>;

const message = (id: string, text: string, createdTime: number): Json => ({
  id,
  text,
  createdTime,
  contentType: "TEXT",
});

function runtime(
  files: Record<string, { accountMid: string; messages: Json[] }>,
  options: {
    memory?: Record<string, Json[]>;
    unsent?: Set<string>;
    owner?: { current: object | null };
  } = {},
) {
  const reads: string[] = [];
  const masked: string[] = [];
  const owner = options.owner ?? { current: {} };
  const stamps: Record<string, string> = {};
  for (const chat of Object.keys(files)) stamps[chat] = "1";
  return {
    reads,
    masked,
    stamps,
    owner,
    runtime: {
      session: () =>
        owner.current ? { accountMid: "u-me", owner: owner.current } : null,
      stamp: (chat: string) => Promise.resolve(stamps[chat] ?? null),
      disk: (chat: string) => {
        reads.push(chat);
        const file = files[chat];
        return file
          ? Promise.resolve(file)
          : Promise.reject(new Error("missing"));
      },
      memory: (chat: string) => options.memory?.[chat] ?? [],
      mask: (_chat: string, messages: Json[]) => {
        masked.push(...messages.map((m) => String(m.id)));
        return Promise.resolve(
          messages.map((m) =>
            options.unsent?.has(String(m.id))
              ? { ...m, contentType: "UNSENT" }
              : m
          ),
        );
      },
    },
  };
}

Deno.test("chat list is validated, deduplicated and bounded", () => {
  assertEquals(
    globalSearchChats(["c1", "c1", "x-bad", 7, "u2", "../r3", "r3"]),
    ["c1", "u2", "r3"],
  );
  const many = Array.from({ length: GLOBAL_MAX_CHATS + 5 }, (_, i) => `c${i}`);
  assertEquals(globalSearchChats(many).length, GLOBAL_MAX_CHATS);
  assertThrows(() => globalSearchChats("c1"), Error, "invalid_chat");
});

Deno.test("results are grouped by chat, newest match first", async () => {
  const fixture = runtime({
    c1: {
      accountMid: "u-me",
      messages: [
        message("1", "lunch at noon", 10),
        message("2", "Lunch again", 40),
        message("3", "nothing here", 50),
        message("4", "lunch", 41),
        message("5", "lunch!", 42),
      ],
    },
    c2: { accountMid: "u-me", messages: [message("9", "LUNCH?", 45)] },
    c3: { accountMid: "u-me", messages: [message("8", "dinner", 99)] },
  });
  const search = createGlobalSearch(fixture.runtime);
  const page = await search.search(["c1", "c2", "c3"], "  lunch ");
  assertEquals(page.groups.map((g) => g.chatMid), ["c2", "c1"]);
  assertEquals(page.totalChats, 2);
  assertEquals(page.totalMessages, 5);
  assertEquals(page.hasMore, false);
  const c1 = page.groups[1];
  assertEquals(c1.total, 4);
  assertEquals(c1.messages.length, GLOBAL_HITS_PER_CHAT);
  assertEquals(c1.messages.map((m) => m.id), ["5", "4", "2"]);
  // Only matching messages are masked; the non-matching chat is never masked.
  assertEquals(fixture.masked.sort(), ["1", "2", "4", "5", "9"]);
});

Deno.test("only the requested chats from the signed-in account are searched", async () => {
  const fixture = runtime({
    c1: { accountMid: "u-other", messages: [message("1", "secret", 1)] },
    c2: { accountMid: "u-me", messages: [message("2", "secret", 2)] },
    c3: { accountMid: "u-me", messages: [message("3", "secret", 3)] },
  }, { memory: { c1: [message("7", "secret too", 7)] } });
  const search = createGlobalSearch(fixture.runtime);
  const page = await search.search(["c1", "c2"], "secret");
  assertEquals(page.groups.map((g) => g.chatMid), ["c1", "c2"]);
  assertEquals(page.groups[0].messages.map((m) => m.id), ["7"]);
  assertEquals(fixture.reads.includes("c3"), false);
});

Deno.test("unsent messages are left out after masking", async () => {
  const fixture = runtime({
    c1: { accountMid: "u-me", messages: [message("1", "gone", 1)] },
    c2: {
      accountMid: "u-me",
      messages: [message("2", "gone", 2), message("3", "gone", 3)],
    },
  }, { unsent: new Set(["1", "3"]) });
  const page = await createGlobalSearch(fixture.runtime).search(
    ["c1", "c2"],
    "gone",
  );
  assertEquals(page.groups.map((g) => g.chatMid), ["c2"]);
  assertEquals(page.groups[0].total, 1);
});

Deno.test("saved files are reread only when they change", async () => {
  const fixture = runtime({
    c1: { accountMid: "u-me", messages: [message("1", "hello", 1)] },
  });
  const search = createGlobalSearch(fixture.runtime);
  await search.search(["c1"], "hel");
  await search.search(["c1"], "hell");
  assertEquals(fixture.reads, ["c1"]);
  fixture.stamps.c1 = "2";
  await search.search(["c1"], "hello");
  assertEquals(fixture.reads, ["c1", "c1"]);
  search.clear();
  await search.search(["c1"], "hello");
  assertEquals(fixture.reads.length, 3);
  // A new login drops what the previous session read.
  fixture.owner.current = {};
  await search.search(["c1"], "hello");
  assertEquals(fixture.reads.length, 4);
});

Deno.test("an empty query reads nothing", async () => {
  const fixture = runtime({
    c1: { accountMid: "u-me", messages: [message("1", "hello", 1)] },
  });
  const page = await createGlobalSearch(fixture.runtime).search(["c1"], "  ");
  assertEquals(page.totalChats, 0);
  assertEquals(fixture.reads, []);
});

Deno.test("a newer search or a logout cancels a scan", async () => {
  const owner = { current: {} as object | null };
  let release: () => void = () => {};
  const gate = new Promise<void>((resolve) => {
    release = resolve;
  });
  const fixture = runtime({
    c1: { accountMid: "u-me", messages: [message("1", "x", 1)] },
  }, { owner });
  const search = createGlobalSearch({
    ...fixture.runtime,
    stamp: async () => {
      await gate;
      return "1";
    },
  });
  const first = search.search(["c1"], "x");
  const second = search.search(["c1"], "x");
  release();
  await assertRejects(() => first, Error, "message_search_cancelled");
  assertEquals((await second).totalChats, 1);

  let releaseAgain: () => void = () => {};
  const gateAgain = new Promise<void>((resolve) => {
    releaseAgain = resolve;
  });
  const third = createGlobalSearch({
    ...fixture.runtime,
    stamp: async () => {
      await gateAgain;
      return "1";
    },
  }).search(["c1"], "x");
  owner.current = null;
  releaseAgain();
  await assertRejects(() => third, Error, "message_search_cancelled");
  await assertRejects(
    () => createGlobalSearch(fixture.runtime).search(["c1"], "x"),
    Error,
    "not_logged_in",
  );
});

Deno.test("chat pages are stable and report whether more remain", () => {
  const hits = Array.from({ length: GLOBAL_PAGE_SIZE + 3 }, (_, i) => ({
    chatMid: `c${String(i).padStart(2, "0")}`,
    total: 2,
    messages: [message(String(i), "x", i % 2 ? 5 : 9)],
  }));
  const first = pageChatHits(hits, 0);
  assertEquals(first.groups.length, GLOBAL_PAGE_SIZE);
  assertEquals(first.hasMore, true);
  assertEquals(first.totalMessages, 2 * (GLOBAL_PAGE_SIZE + 3));
  assertEquals(first.groups[0].chatMid, "c00");
  assertEquals(first.groups[1].chatMid, "c02");
  const second = pageChatHits(hits, GLOBAL_PAGE_SIZE);
  assertEquals(second.groups.length, 3);
  assertEquals(second.hasMore, false);
  assertEquals(pageChatHits(hits, -4).offset, 0);
});

Deno.test("warming reads each chat once and searches reuse it", async () => {
  const fixture = runtime({
    c1: { accountMid: "u-me", messages: [message("1", "hello", 1)] },
    c2: { accountMid: "u-other", messages: [message("2", "hello", 2)] },
  });
  const search = createGlobalSearch(fixture.runtime);
  const [warmed, page] = await Promise.all([
    search.warm(["c1", "c2"]),
    search.search(["c1", "c2"], "hello"),
  ]);
  assertEquals(warmed, { chats: 2 });
  assertEquals(page.groups.map((g) => g.chatMid), ["c1"]);
  assertEquals(fixture.reads.sort(), ["c1", "c2"]);
  await search.search(["c1", "c2"], "hell");
  assertEquals(fixture.reads.length, 2);
});

Deno.test("a read that finishes after clear() is not kept", async () => {
  let release: () => void = () => {};
  const gate = new Promise<void>((resolve) => {
    release = resolve;
  });
  const fixture = runtime({
    c1: { accountMid: "u-me", messages: [message("1", "hello", 1)] },
  });
  const search = createGlobalSearch({
    ...fixture.runtime,
    disk: async (chat: string) => {
      await gate;
      return fixture.runtime.disk(chat);
    },
  });
  const warming = search.warm(["c1"]);
  await Promise.resolve();
  search.clear();
  release();
  await warming;
  await search.search(["c1"], "hello");
  assertEquals(fixture.reads.length, 2);
});

Deno.test("a scan lets other work run between chats", async () => {
  const order: string[] = [];
  const fixture = runtime({
    c1: { accountMid: "u-me", messages: [message("1", "x", 1)] },
    c2: { accountMid: "u-me", messages: [message("2", "x", 2)] },
  });
  const search = createGlobalSearch({
    ...fixture.runtime,
    disk: (chat: string) => {
      order.push(`read ${chat}`);
      // An incoming event queued while the first chat is scanned.
      if (chat === "c1") setTimeout(() => order.push("event"), 0);
      return fixture.runtime.disk(chat);
    },
  });
  assertEquals((await search.search(["c1", "c2"], "x")).totalChats, 2);
  assertEquals(order, ["read c1", "event", "read c2"]);
});
