import { assertEquals } from "@std/assert";
import { contactDisplayName, friendName } from "../src/contacts.ts";

Deno.test("your rename of a friend wins over their own name", () => {
  assertEquals(
    contactDisplayName(
      { displayName: "Dave", displayNameOverridden: " Big Dave " },
      "u1",
    ),
    "Big Dave",
  );
  assertEquals(
    contactDisplayName(
      { displayName: "Dave", displayNameOverridden: "" },
      "u1",
    ),
    "Dave",
  );
  assertEquals(contactDisplayName({ displayName: "  " }, "u1"), "u1");
  assertEquals(contactDisplayName(null, "u1"), "u1");
  assertEquals(
    friendName({
      mid: "u1",
      raw: { contact: { displayName: "Dave", displayNameOverridden: "D" } },
    }),
    "D",
  );
  assertEquals(friendName({ mid: "u1", raw: null }), "u1");
});
