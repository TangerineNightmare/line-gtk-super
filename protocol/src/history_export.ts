import { callHistoryOf } from "./call_history.ts";
import { normalizeChatEvent } from "./chat_events.ts";

type Json = Record<string, unknown>;

/** Fields the client needs to write one line of an exported history. */
const EXPORTED_FIELDS = [
  "id",
  "from",
  "to",
  "mine",
  "createdTime",
  "contentType",
  "text",
  "fileName",
  "durationMs",
  "decryptionFailed",
  "chatEvent",
  "callHistory",
  "flex",
  "location",
] as const;

const DELIVERED = /^\d+$/;
/** Group events seen live and saved apart from the history. */
const LIVE_EVENT = /^event:/;

/**
 * Oldest first; IDs beyond JavaScript's safe integers keep their order, and a
 * live group event goes after a message sent in the same millisecond.
 */
function chronological(a: Json, b: Json): number {
  const time = (Number(a.createdTime) || 0) - (Number(b.createdTime) || 0);
  if (time) return time;
  const ia = String(a.id), ib = String(b.id);
  const da = DELIVERED.test(ia), db = DELIVERED.test(ib);
  if (da && db) {
    const aa = BigInt(ia), bb = BigInt(ib);
    return aa < bb ? -1 : aa > bb ? 1 : 0;
  }
  if (da !== db) return da ? -1 : 1;
  return ia < ib ? -1 : ia > ib ? 1 : 0;
}

/**
 * A chat's saved history as the client writes it to a text file: delivered
 * messages (pending sends have no numeric ID yet) and saved group events,
 * oldest first, with
 * group events and call records in the shape the history view uses. Media is
 * never read; the client writes a placeholder for it.
 */
export function exportMessages(messages: Json[]): Json[] {
  const seen = new Set<string>();
  const kept: Json[] = [];
  for (const raw of messages) {
    const id = String(raw.id ?? "");
    if (!(DELIVERED.test(id) || LIVE_EVENT.test(id)) || seen.has(id)) continue;
    seen.add(id);
    let message = normalizeChatEvent(raw);
    const callHistory = callHistoryOf(message);
    if (callHistory) message = { ...message, contentType: "CALL", callHistory };
    const picked: Json = {};
    for (const field of EXPORTED_FIELDS) {
      if (message[field] !== undefined && message[field] !== null) {
        picked[field] = message[field];
      }
    }
    picked.id = id;
    kept.push(picked);
  }
  return kept.sort(chronological);
}

/**
 * Names this machine already knows for the senders and group-event members
 * of an export, from `known` only: nothing is asked of LINE.
 */
export function exportSenderNames(
  messages: Json[],
  known: (mid: string) => string | undefined,
): Record<string, string> {
  const names: Record<string, string> = {};
  const add = (mid: unknown) => {
    if (typeof mid !== "string" || !/^u[^\s]{1,128}$/.test(mid)) return;
    if (Object.hasOwn(names, mid)) return;
    const name = known(mid)?.trim();
    if (name && name !== mid) names[mid] = name;
  };
  for (const message of messages) {
    add(message.from);
    const event = message.chatEvent as
      | { actorMid?: unknown; targetMids?: unknown }
      | undefined;
    if (event) {
      add(event.actorMid);
      if (Array.isArray(event.targetMids)) event.targetMids.forEach(add);
    }
  }
  return names;
}
