import { join } from "@std/path";
import type { loginWithAuthToken } from "@evex/linejs";
import { loginWithTokenKeys } from "./key_login.ts";
import { openProtocolStorage } from "./protocol_storage.ts";
import { createLineFetch } from "./connection.ts";
import { readPrivateTextFile, writePrivateTextFile } from "./storage.ts";

export type LineDevice = "ANDROID" | "ANDROIDSECONDARY" | "DESKTOPWIN";

// セッションの機種と同じ設定で復元する。PCにはAndroidのバージョンを渡さない。
export function loginInit(device: LineDevice, androidVersion: string) {
  return device === "DESKTOPWIN"
    ? { device }
    : { device, version: androidVersion };
}

export async function createAuthStorage(path: string) {
  const storage = await openProtocolStorage(path);
  if (Deno.build.os !== "windows") await Deno.chmod(path, 0o600);
  return storage;
}

export async function restoreSession(
  token: string,
  device: LineDevice,
  storagePath: string,
  androidVersion: string,
  authenticate: typeof loginWithAuthToken = loginWithTokenKeys,
  fetcher: ReturnType<typeof createLineFetch> = createLineFetch(),
) {
  return await authenticate(token, {
    ...loginInit(device, androidVersion),
    storage: await createAuthStorage(storagePath),
    fetch: fetcher,
  });
}

export function isAppTypeMismatchError(error: unknown): boolean {
  const message = error instanceof Error ? error.message : String(error);
  return message.includes("ApplicationType mismatch");
}

function fallbackDeviceFor(device: LineDevice): LineDevice | null {
  if (device === "DESKTOPWIN") return "ANDROIDSECONDARY";
  if (device === "ANDROIDSECONDARY") return "DESKTOPWIN";
  return null;
}

// A login that failed halfway can leave the refresh token issued for one
// device type while auth-device.txt names the other. Retry once as the other
// secondary device instead of sending the user back to the QR screen.
export async function restoreSessionWithFallback(
  token: string,
  device: LineDevice,
  storagePath: string,
  androidVersion: string,
  authenticate: typeof loginWithAuthToken = loginWithTokenKeys,
  fetcher: ReturnType<typeof createLineFetch> = createLineFetch(),
) {
  try {
    const client = await restoreSession(
      token,
      device,
      storagePath,
      androidVersion,
      authenticate,
      fetcher,
    );
    return { client, device };
  } catch (error) {
    const fallback = fallbackDeviceFor(device);
    if (!fallback || !isAppTypeMismatchError(error)) throw error;
    const client = await restoreSession(
      token,
      fallback,
      storagePath,
      androidVersion,
      authenticate,
      fetcher,
    );
    return { client, device: fallback };
  }
}

export class AuthStore {
  readonly tokenPath: string;
  readonly devicePath: string;

  constructor(dataDir: string) {
    this.tokenPath = join(dataDir, "auth-token.txt");
    this.devicePath = join(dataDir, "auth-device.txt");
  }

  async save(token: string, device: LineDevice): Promise<void> {
    await writePrivateTextFile(this.tokenPath, token);
    await writePrivateTextFile(this.devicePath, device);
  }

  async loadToken(): Promise<string | null> {
    try {
      const token = (await readPrivateTextFile(this.tokenPath)).trim();
      return token || null;
    } catch {
      return null;
    }
  }

  async loadDevice(): Promise<LineDevice> {
    try {
      const device = (await readPrivateTextFile(this.devicePath)).trim();
      if (
        device === "ANDROID" || device === "ANDROIDSECONDARY" ||
        device === "DESKTOPWIN"
      ) {
        return device;
      }
    } catch { /* missing */ }
    return "DESKTOPWIN";
  }

  async clear(): Promise<void> {
    for (const path of [this.tokenPath, this.devicePath]) {
      try {
        await Deno.remove(path);
      } catch (error) {
        if (!(error instanceof Deno.errors.NotFound)) throw error;
      }
    }
  }
}
