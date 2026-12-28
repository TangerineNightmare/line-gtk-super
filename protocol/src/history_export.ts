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

/** Oldest first; IDs beyond JavaScript's safe integers keep their order. */
function chronological(a: Json, b: Json): number {
  const time = (Number(a.createdTime) || 0) - (Number(b.createdTime) || 0);
  if (time) return time;
  const aa = BigInt(String(a.id)), bb = BigInt(String(b.id));
  return aa < bb ? -1 : aa > bb ? 1 : 0;
}

/**
 * A chat's saved history as the client writes it to a text file: delivered
 * messages only (pending sends have no numeric ID yet), oldest first, with
 * group events and call records in the shape the history view uses. Media is
 * never read; the client writes a placeholder for it.
 */
export function exportMessages(messages: Json[]): Json[] {
  const seen = new Set<string>();
  const kept: Json[] = [];
  for (const raw of messages) {
    const id = String(raw.id ?? "");
    if (!/^\d+$/.test(id) || seen.has(id)) continue;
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
