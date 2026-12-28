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

Deno.test("a missing or unusable name falls back to the copy's name", () => {
  const copy = "/data/cache/media/out-1-file.pdf";
  const unusable = [undefined, null, "", "   ", ".", "..", "\u0007"];
  for (const requested of unusable) {
    assertEquals(outgoingFileName(copy, requested), "out-1-file.pdf");
  }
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
