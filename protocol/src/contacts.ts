/** The name to show for a contact: your rename of them, else their own. */
export function contactDisplayName(
  contact:
    | { displayName?: string | null; displayNameOverridden?: string | null }
    | null
    | undefined,
  fallback: string,
): string {
  const overridden = typeof contact?.displayNameOverridden === "string"
    ? contact.displayNameOverridden.trim()
    : "";
  if (overridden) return overridden;
  const own = typeof contact?.displayName === "string"
    ? contact.displayName.trim()
    : "";
  return own || fallback;
}

export function friendName(user: { mid: string; raw: unknown }): string {
  const raw = user.raw as
    | {
      contact?: { displayName?: string; displayNameOverridden?: string };
    }
    | null
    | undefined;
  return contactDisplayName(raw?.contact, user.mid);
}

export function contactKind(
  contact: unknown,
  previousKind?: string,
): "bot" | "dm" {
  const raw = contact && typeof contact === "object"
    ? contact as Record<string, unknown>
    : {};
  // 追加方法の列挙値だけでなく、公式アカウントの能力フラグも確認する。
  const type = String(raw.type ?? "").toUpperCase();
  const attributes = Number(raw.attributes ?? 0);
  return previousKind === "bot" || type === "8" || type.includes("BOT") ||
      raw.capableBuddy === true ||
      (Number.isSafeInteger(attributes) && attributes >= 0 &&
        (attributes & 32) !== 0)
    ? "bot"
    : "dm";
}

export function profileUrl(picturePath?: string | null): string | null {
  if (!picturePath) return null;
  if (picturePath.startsWith("http")) return picturePath;
  return `https://profile.line-scdn.net${
    picturePath.startsWith("/") ? "" : "/"
  }${picturePath}`;
}

export function picturePathOf(
  profile: Record<string, unknown> | null | undefined,
): string | null {
  if (!profile) return null;
  const candidates: unknown[] = [
    profile.picturePath,
    profile.pictureStatus,
    (profile as { picture?: { path?: string } }).picture?.path,
    (profile as { raw?: { contact?: { picturePath?: string } } }).raw?.contact
      ?.picturePath,
  ];
  for (const raw of candidates) {
    if (typeof raw === "string" && raw.trim()) return raw.trim();
  }
  return null;
}

export type ContactEntry = {
  name: string;
  picturePath: string | null;
  kind: string;
  muted: boolean;
};

/**
 * A contact as just read from LINE, over what was known of it. A cleared
 * rename falls back to their own name, never to the old rename, and
 * `pictureChanged` says the cached profile picture is out of date.
 */
export function refreshedContact(
  mid: string,
  contact: Record<string, unknown> | null | undefined,
  previous: ContactEntry | undefined,
): { entry: ContactEntry; pictureChanged: boolean } {
  const named = typeof contact?.displayName === "string" ||
    typeof contact?.displayNameOverridden === "string";
  const picture = typeof contact?.picturePath === "string" &&
      contact.picturePath.trim()
    ? contact.picturePath.trim()
    : null;
  const picturePath = picture ?? previous?.picturePath ?? null;
  return {
    entry: {
      // Only a reply without names keeps the name known before.
      name: contactDisplayName(
        contact as Parameters<typeof contactDisplayName>[0],
        named ? mid : previous?.name || mid,
      ),
      picturePath,
      kind: contactKind(contact, previous?.kind),
      muted: !!contact?.notificationDisabled,
    },
    pictureChanged: !!previous && !!picture &&
      picture !== (previous.picturePath ?? null),
  };
}
