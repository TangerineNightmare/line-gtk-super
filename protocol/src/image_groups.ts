/**
 * Photos sent together in LINE carry the same group tags in their content
 * metadata: GID names the group, GSEQ is the photo's place (from 1) and
 * GTOTAL how many photos the group has. The client shows such a group as one
 * grid instead of a bubble per photo.
 */

export type ImageGroup = {
  id: string;
  seq: number;
  total: number;
};

/** LINE lets a person pick at most this many photos at once. */
const MOST_PHOTOS = 100;

function wholeNumber(value: unknown): number | null {
  const text = String(value ?? "").trim();
  if (!/^\d{1,4}$/.test(text)) return null;
  return Number(text);
}

/** The group a received message belongs to, or null when it has none. */
export function imageGroupOf(
  meta: Record<string, unknown> | null | undefined,
): ImageGroup | null {
  if (!meta) return null;
  const id = String(meta.GID ?? "").trim();
  if (!id || id.length > 128) return null;
  const seq = wholeNumber(meta.GSEQ);
  const total = wholeNumber(meta.GTOTAL);
  if (seq === null || total === null) return null;
  if (total < 2 || total > MOST_PHOTOS || seq < 1 || seq > total) return null;
  return { id, seq, total };
}
