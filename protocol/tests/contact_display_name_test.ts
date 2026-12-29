import { assertEquals } from "@std/assert";
import {
  contactDisplayName,
  friendName,
  refreshedContact,
} from "../src/contacts.ts";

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

Deno.test("a refreshed contact drops a cleared rename and flags a new picture", () => {
  const previous = {
    name: "Big Dave",
    picturePath: "/old",
    kind: "dm",
    muted: false,
  };
  const cleared = refreshedContact(
    "u1",
    { displayName: "", displayNameOverridden: "", picturePath: "/old" },
    previous,
  );
  assertEquals(cleared.entry.name, "u1");
  assertEquals(cleared.pictureChanged, false);
  const renamed = refreshedContact(
    "u1",
    { displayName: "Dave", displayNameOverridden: "", picturePath: "/new" },
    previous,
  );
  assertEquals(renamed.entry, {
    name: "Dave",
    picturePath: "/new",
    kind: "dm",
    muted: false,
  });
  assertEquals(renamed.pictureChanged, true);
  // A reply without names or picture keeps what was known.
  const bare = refreshedContact("u1", { notificationDisabled: true }, previous);
  assertEquals(bare.entry, { ...previous, muted: true });
  assertEquals(bare.pictureChanged, false);
  // Someone seen for the first time has no old picture to replace.
  assertEquals(
    refreshedContact("u2", { displayName: "An", picturePath: "/p" }, undefined)
      .pictureChanged,
    false,
  );
});
