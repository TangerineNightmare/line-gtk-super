import { assertEquals, assertRejects, assertStrictEquals } from "@std/assert";
import { join } from "@std/path";
import {
  openProtocolStorage,
  ProtocolStorage,
} from "../src/protocol_storage.ts";

Deno.test("storage serializes updates and preserves existing fields", async () => {
  const root = await Deno.makeTempDir();
  try {
    const path = join(root, "storage.json");
    const original = { unrelated: "keep", "e2ee:0": "old", "e2ee:1": "old2" };
    await Deno.writeTextFile(path, JSON.stringify(original));
    const storage = new ProtocolStorage(path);
    const writes = Array.from(
      { length: 20 },
      (_, i) => storage.set(`key${i}`, i),
    );
    await storage.flush();
    await Promise.all(writes);
    assertEquals(await storage.get("unrelated"), "keep");
    assertEquals(await storage.get("e2ee:0"), "old");
    assertEquals(await storage.get("e2ee:1"), "old2");
    const result = JSON.parse(await Deno.readTextFile(path));
    assertEquals(Object.keys(result).length, 23);
    if (Deno.build.os !== "windows") {
      assertEquals((await Deno.stat(path)).mode! & 0o777, 0o600);
    }
    const leftovers = [...Deno.readDirSync(root)].map((entry) => entry.name);
    assertEquals(leftovers, ["storage.json"]);
  } finally {
    await Deno.remove(root, { recursive: true });
  }
});

Deno.test("malformed storage fails without replacing the source", async () => {
  const root = await Deno.makeTempDir();
  try {
    const path = join(root, "storage.json");
    await Deno.writeTextFile(path, "{");
    const storage = new ProtocolStorage(path);
    await assertRejects(() => storage.set("secret", "value"));
    await assertRejects(
      () => storage.flush(),
      TypeError,
      "Invalid protocol storage document",
    );
    assertEquals(await Deno.readTextFile(path), "{");
  } finally {
    await Deno.remove(root, { recursive: true });
  }
});

Deno.test("opening storage creates an empty document and shares one writer", async () => {
  const root = await Deno.makeTempDir();
  try {
    const path = join(root, "nested", "storage.json");
    const first = await openProtocolStorage(path);
    assertEquals(JSON.parse(await Deno.readTextFile(path)), {});
    const second = await openProtocolStorage(path);
    assertStrictEquals(first, second);
    await Promise.all([first.set("a", 1), second.set("b", 2)]);
    assertEquals(JSON.parse(await Deno.readTextFile(path)), { a: 1, b: 2 });
  } finally {
    await Deno.remove(root, { recursive: true });
  }
});
