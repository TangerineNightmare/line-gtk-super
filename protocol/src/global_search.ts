import {
  matchesQuery,
  searchMessages,
  searchNeedle,
} from "./message_search.ts";

type Json = Record<string, unknown>;

/** Chats per result page; each chat shows its newest few matches. */
export const GLOBAL_PAGE_SIZE = 20;
export const GLOBAL_HITS_PER_CHAT = 3;
/** Upper bound on the chat list one request may name. */
export const GLOBAL_MAX_CHATS = 5000;
/** Saved histories stay decrypted in memory this long after the last search. */
export const GLOBAL_CACHE_IDLE_MS = 3 * 60_000;

const CHAT_MID = /^[ucr][A-Za-z0-9_-]{1,128}$/;

/**
 * The chats the client asked for, in order and without duplicates. The client
 * leaves out hidden chats, so the sidecar never searches beyond this list.
 */
export function globalSearchChats(value: unknown): string[] {
  if (!Array.isArray(value)) throw new Error("invalid_chat");
  const chats = new Set<string>();
  for (const item of value) {
    if (typeof item === "string" && CHAT_MID.test(item)) chats.add(item);
    if (chats.size >= GLOBAL_MAX_CHATS) break;
  }
  return [...chats];
}

export interface ChatHits {
  chatMid: string;
  total: number;
  messages: Json[];
}

/** One chat's matches: the total and its newest few, newest first. */
export function chatHits(
  chatMid: string,
  messages: Json[],
  query: string,
): ChatHits | null {
  const page = searchMessages(messages, query);
  if (!page.total) return null;
  return {
    chatMid,
    total: page.total,
    messages: page.messages.slice(0, GLOBAL_HITS_PER_CHAT),
  };
}

const newest = (hits: ChatHits) => Number(hits.messages[0]?.createdTime) || 0;

/** Chats with the most recent match first, a page of chats at a time. */
export function pageChatHits(hits: ChatHits[], offset = 0) {
  const sorted = hits.slice().sort((a, b) =>
    newest(b) - newest(a) ||
    (a.chatMid < b.chatMid ? -1 : a.chatMid > b.chatMid ? 1 : 0)
  );
  const start = Number.isSafeInteger(offset) && offset >= 0 ? offset : 0;
  return {
    groups: sorted.slice(start, start + GLOBAL_PAGE_SIZE),
    totalChats: sorted.length,
    totalMessages: sorted.reduce((sum, chat) => sum + chat.total, 0),
    offset: start,
    hasMore: start + GLOBAL_PAGE_SIZE < sorted.length,
  };
}

export interface GlobalSearchRuntime {
  session: () => { accountMid: string; owner: object } | null;
  /** A value that changes whenever the saved file changes; null if absent. */
  stamp: (chatMid: string) => Promise<string | null>;
  disk: (chatMid: string) => Promise<{ accountMid: unknown; messages: Json[] }>;
  memory: (chatMid: string) => Json[];
  mask: (chatMid: string, messages: Json[]) => Promise<Json[]>;
  /** Run `drop` once searching has been idle; returns a cancel function. */
  idle?: (drop: () => void) => () => void;
}

/**
 * Search the saved history of many chats. Decrypted files are kept until the
 * search goes idle so that typing does not reread every chat on each change;
 * a file is reread when its stamp changes. A newer search, a logout or an
 * account switch cancels a scan in progress.
 */
export function createGlobalSearch(runtime: GlobalSearchRuntime) {
  let generation = 0;
  let owner: object | null = null;
  // Bumped by clear(), so a read that finishes afterwards is not kept.
  let epoch = 0;
  const saved = new Map<
    string,
    { stamp: string; accountMid: string; messages: Json[] }
  >();
  const reading = new Map<string, Promise<Json[]>>();
  let cancelIdle: (() => void) | null = null;

  const clear = () => {
    cancelIdle?.();
    cancelIdle = null;
    saved.clear();
    reading.clear();
    epoch++;
  };

  const adopt = (session: { owner: object }) => {
    if (owner !== session.owner) {
      clear();
      owner = session.owner;
    }
  };

  const restartIdle = () => {
    cancelIdle?.();
    cancelIdle = runtime.idle?.(clear) ?? null;
  };

  /** Concurrent callers (warming and searching) share one read per chat. */
  function savedMessages(chatMid: string, accountMid: string) {
    const key = `${accountMid}:${chatMid}`;
    const running = reading.get(key);
    if (running) return running;
    const read = readSaved(chatMid, accountMid, epoch).finally(() => {
      if (reading.get(key) === read) reading.delete(key);
    });
    reading.set(key, read);
    return read;
  }

  async function readSaved(chatMid: string, accountMid: string, at: number) {
    let stamp: string | null = null;
    try {
      stamp = await runtime.stamp(chatMid);
    } catch {
      stamp = null;
    }
    if (stamp === null) {
      saved.delete(chatMid);
      return [];
    }
    const known = saved.get(chatMid);
    if (known?.stamp === stamp && known.accountMid === accountMid) {
      return known.messages;
    }
    try {
      const stored = await runtime.disk(chatMid);
      const messages = stored.accountMid === accountMid ? stored.messages : [];
      if (at === epoch) saved.set(chatMid, { stamp, accountMid, messages });
      return messages;
    } catch {
      /* Unreadable saved history still permits searching what is in memory. */
      saved.delete(chatMid);
      return [];
    }
  }

  /**
   * Let sends and incoming events run between chats: a search folds every
   * saved message, and the only other awaits may finish at once.
   */
  const yieldTurn = () => new Promise<void>((done) => setTimeout(done, 0));

  async function search(chatMids: string[], query: string, offset = 0) {
    const session = runtime.session();
    if (!session) throw new Error("not_logged_in");
    adopt(session);
    const mine = ++generation;
    const check = () => {
      if (mine !== generation || runtime.session()?.owner !== session.owner) {
        throw new Error("message_search_cancelled");
      }
    };
    const needle = searchNeedle(query);
    const hits: ChatHits[] = [];
    if (needle) {
      for (const [index, chatMid] of chatMids.entries()) {
        if (index) {
          await yieldTurn();
          check();
        }
        const disk = await savedMessages(chatMid, session.accountMid);
        check();
        const merged = new Map<string, Json>();
        for (const message of [...disk, ...runtime.memory(chatMid)]) {
          merged.set(String(message.id), message);
        }
        // Masking can only remove matches, so mask just the candidates.
        const candidates = [...merged.values()].filter((message) =>
          matchesQuery(message, needle)
        );
        if (!candidates.length) continue;
        const masked = await runtime.mask(chatMid, candidates);
        check();
        const found = chatHits(chatMid, masked, query);
        if (found) hits.push(found);
      }
    }
    restartIdle();
    return pageChatHits(hits, offset);
  }

  /**
   * Read the saved histories ahead of the first search, for example when the
   * search window opens. Stops when the session changes.
   */
  async function warm(chatMids: string[]) {
    const session = runtime.session();
    if (!session) throw new Error("not_logged_in");
    adopt(session);
    let read = 0;
    for (const [index, chatMid] of chatMids.entries()) {
      if (index) await yieldTurn();
      if (runtime.session()?.owner !== session.owner) {
        throw new Error("message_search_cancelled");
      }
      await savedMessages(chatMid, session.accountMid);
      read++;
    }
    restartIdle();
    return { chats: read };
  }

  return { search, warm, clear };
}
