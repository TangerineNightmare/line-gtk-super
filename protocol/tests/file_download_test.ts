import { assert, assertEquals } from "@std/assert";
import { cacheFileName } from "../src/outgoing_media.ts";

Deno.test("cache names fit the file name limit and keep the extension", () => {
  const short = cacheFileName("100", "note.txt");
  assertEquals(short, "100.note.txt");
  assertEquals(cacheFileName("100", "a/b\\c.txt"), "100.a_b_c.txt");
  const long = cacheFileName("101", `${"ก".repeat(100)}.txt`);
  assert(new TextEncoder().encode(long).length <= 240);
  assert(long.startsWith("101.ก"));
  assert(long.endsWith(".txt"));
});
