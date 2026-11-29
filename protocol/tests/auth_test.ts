import { assertEquals, assertRejects } from "@std/assert";
import type { Client } from "@evex/linejs";
import { join } from "@std/path";
import { AuthStore, restoreSessionWithFallback } from "../src/auth.ts";

Deno.test("auth lifecycle uses private files", async () => {
  const directory = await Deno.makeTempDir({ prefix: "line-gtk-auth-" });
  try {
    const store = new AuthStore(directory);
    assertEquals(await store.loadToken(), null);
    await store.save("secret-token", "ANDROIDSECONDARY");
    assertEquals(await store.loadToken(), "secret-token");
    assertEquals(await store.loadDevice(), "ANDROIDSECONDARY");
    if (Deno.build.os !== "windows") {
      assertEquals((await Deno.stat(store.tokenPath)).mode! & 0o777, 0o600);
    }
    await store.clear();
    assertEquals(await store.loadToken(), null);
  } finally {
    await Deno.remove(directory, { recursive: true });
  }
});

Deno.test("ApplicationType mismatch retries once as the other secondary device", async () => {
  const directory = await Deno.makeTempDir({ prefix: "line-gtk-auth-fb-" });
  const storagePath = join(directory, "storage.json");
  const fetcher = (() => Promise.reject(new Error("offline"))) as never;
  try {
    const tried: string[] = [];
    const restored = await restoreSessionWithFallback(
      "fixture-token",
      "DESKTOPWIN",
      storagePath,
      "26.6.2",
      (token, init) => {
        tried.push(String(init.device));
        if (init.device === "DESKTOPWIN") {
          return Promise.reject(
            new Error(
              `Request internal failed, getProfile(/S4) -> ${
                JSON.stringify({
                  code: "AUTHENTICATION_FAILED",
                  reason: "ApplicationType mismatch",
                })
              }`,
            ),
          );
        }
        assertEquals(init.version, "26.6.2");
        return Promise.resolve({ authToken: token } as Client);
      },
      fetcher,
    );
    assertEquals(tried, ["DESKTOPWIN", "ANDROIDSECONDARY"]);
    assertEquals(restored.device, "ANDROIDSECONDARY");
    assertEquals(restored.client.authToken, "fixture-token");

    tried.length = 0;
    await assertRejects(
      () =>
        restoreSessionWithFallback(
          "fixture-token",
          "DESKTOPWIN",
          storagePath,
          "26.6.2",
          (_token, init) => {
            tried.push(String(init.device));
            return Promise.reject(new Error("NOT_AUTHORIZED_DEVICE"));
          },
          fetcher,
        ),
      Error,
      "NOT_AUTHORIZED_DEVICE",
    );
    assertEquals(tried, ["DESKTOPWIN"]);
  } finally {
    await Deno.remove(directory, { recursive: true });
  }
});
