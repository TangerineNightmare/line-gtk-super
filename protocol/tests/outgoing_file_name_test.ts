import { assertEquals } from "@std/assert";
import { outgoingFileName } from "../src/outgoing_media.ts";

Deno.test("the recipient sees the picked name, not the cache copy's", () => {
  const copy = "/data/cache/media/out-1734567-Bo_co.pdf";
  assertEquals(
    outgoingFileName(copy, "Báo cáo quý 4.pdf"),
    "Báo cáo quý 4.pdf",
  );
  assertEquals(outgoingFileName(copy, "Ảnh Tết.zip"), "Ảnh Tết.zip");
});

Deno.test("a missing or unusable name never shows the cache's time stamp", () => {
  const unusable = [undefined, null, "", "   ", ".", "..", "\u0007", "\u202e"];
  for (const requested of unusable) {
    assertEquals(
      outgoingFileName("/data/cache/media/out-1734567-Bocao.pdf", requested),
      "Bocao.pdf",
    );
    assertEquals(
      outgoingFileName("/data/cache/media/out-1734567-.pdf", requested),
      "file.pdf",
    );
  }
  assertEquals(outgoingFileName("/data/stickers/42.png"), "42.png");
  assertEquals(outgoingFileName(""), "file");
});

Deno.test("a picked name loses C1 controls and bidi or format marks", () => {
  const copy = "/data/cache/media/out-1-x.pdf";
  assertEquals(
    outgoingFileName(copy, "invoice\u202efdp.exe"),
    "invoicefdp.exe",
  );
  assertEquals(
    outgoingFileName(copy, "\ufeff\u200ea\u2066b\u2069\u0085c\u061c.txt"),
    "abc.txt",
  );
});

Deno.test("a picked name never carries a folder or control characters", () => {
  const copy = "/data/cache/media/out-1-x.txt";
  assertEquals(outgoingFileName(copy, "../../etc/passwd"), "passwd");
  assertEquals(outgoingFileName(copy, "C:\\Users\\a\\note.txt"), "note.txt");
  assertEquals(outgoingFileName(copy, "ghi\nchú.txt"), "ghichú.txt");
});

Deno.test("names are composed and kept within 200 bytes", () => {
  const copy = "/data/cache/media/out-1-x.txt";
  // "e" + combining circumflex + combining acute, as macOS may store it.
  assertEquals(outgoingFileName(copy, "Tie\u0302\u0301ng.txt"), "Tiếng.txt");
  const long = outgoingFileName(copy, "Ả".repeat(150) + ".docx");
  assertEquals(long.endsWith(".docx"), true);
  assertEquals(new TextEncoder().encode(long).length <= 200, true);
  assertEquals(long, "Ả".repeat(65) + ".docx");
});
