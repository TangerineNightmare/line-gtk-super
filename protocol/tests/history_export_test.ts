import { assertEquals } from "@std/assert";
import { exportMessages } from "../src/history_export.ts";

const message = (id: string, createdTime: number, extra = {}) => ({
  id,
  text: `m${id}`,
  from: "u1",
  to: "c1",
  mine: false,
  createdTime,
  contentType: "NONE",
  ...extra,
});

Deno.test("export is oldest first, exact for large IDs, without pending sends or repeats", () => {
  const exported = exportMessages([
    message("30", 3),
    message("9007199254740995", 2),
    message("9007199254740993", 2),
    message("pending-1", 4),
    message("10", 1),
    message("30", 3, { text: "copy kept in memory" }),
  ]);
  assertEquals(exported.map((m) => m.id), [
    "10",
    "9007199254740993",
    "9007199254740995",
    "30",
  ]);
  assertEquals(exported[3].text, "m30");
});

Deno.test("export keeps only the fields a text line needs", () => {
  const [exported] = exportMessages([
    message("1", 1, {
      contentType: "FILE",
      fileName: "report.pdf",
      filePath: "/home/me/.cache/report.pdf",
      imagePath: "/home/me/.cache/thumb.png",
      reactions: [{ mid: "u2" }],
      location: null,
    }),
  ]);
  assertEquals(exported, {
    id: "1",
    text: "m1",
    from: "u1",
    to: "c1",
    mine: false,
    createdTime: 1,
    contentType: "FILE",
    fileName: "report.pdf",
  });
});

Deno.test("export writes group events in the history view's shape", () => {
  const event = { kind: "joined", actorMid: "", targetMids: ["u2"] };
  const [exported] = exportMessages([
    message("1", 1, { contentType: "CHAT_EVENT", chatEvent: event }),
  ]);
  assertEquals(exported.contentType, "CHAT_EVENT");
  assertEquals(exported.chatEvent, event);
  assertEquals(exported.text, "");
});
