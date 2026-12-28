import { assertEquals } from "@std/assert";
import { imageGroupOf } from "../src/image_groups.ts";

Deno.test("photos sent together name their group, place and count", () => {
  assertEquals(
    imageGroupOf({ GID: "571234", GSEQ: "2", GTOTAL: "4" }),
    { id: "571234", seq: 2, total: 4 },
  );
});

Deno.test("messages without complete group tags are not grouped", () => {
  assertEquals(imageGroupOf(undefined), null);
  assertEquals(imageGroupOf({}), null);
  assertEquals(imageGroupOf({ GID: "1", GSEQ: "1" }), null);
  assertEquals(imageGroupOf({ GSEQ: "1", GTOTAL: "2" }), null);
  assertEquals(imageGroupOf({ GID: " ", GSEQ: "1", GTOTAL: "2" }), null);
});

Deno.test("group tags that cannot describe a real group are ignored", () => {
  // A single photo is not a group.
  assertEquals(imageGroupOf({ GID: "7", GSEQ: "1", GTOTAL: "1" }), null);
  assertEquals(imageGroupOf({ GID: "7", GSEQ: "0", GTOTAL: "3" }), null);
  assertEquals(imageGroupOf({ GID: "7", GSEQ: "4", GTOTAL: "3" }), null);
  assertEquals(imageGroupOf({ GID: "7", GSEQ: "-1", GTOTAL: "3" }), null);
  assertEquals(imageGroupOf({ GID: "7", GSEQ: "1.5", GTOTAL: "3" }), null);
  assertEquals(imageGroupOf({ GID: "7", GSEQ: "1", GTOTAL: "101" }), null);
  assertEquals(
    imageGroupOf({ GID: "x".repeat(129), GSEQ: "1", GTOTAL: "2" }),
    null,
  );
});
