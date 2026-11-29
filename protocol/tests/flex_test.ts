import { assertEquals } from "@std/assert";
import { createMessageView } from "../src/message_view.ts";

const { extractFlex } = createMessageView({
  normType: (value) => String(value ?? "NONE"),
  existingFullImage: () => Promise.resolve(null),
  existingImage: () => Promise.resolve(null),
  mediaDest: () => "",
  thumbDest: () => "",
  isValidAudioFile: () => Promise.resolve(false),
  uiMediaPath: () => Promise.resolve(null),
  stickerDir: "",
});

Deno.test("Flex keeps the layout tree for native rendering", () => {
  const contents = {
    type: "bubble",
    header: {
      type: "box",
      layout: "vertical",
      contents: [{ type: "text", text: "Reminder" }],
    },
    body: {
      type: "box",
      layout: "vertical",
      contents: Array.from(
        { length: 30 },
        (_, i) => ({ type: "text", text: `Field ${i}` }),
      ),
    },
  };
  assertEquals(
    extractFlex({ FLEX_JSON: JSON.stringify(contents) })?.contents,
    contents,
  );
  const wrapped = extractFlex({
    FLEX_JSON: JSON.stringify({ type: "flex", altText: "Schedule", contents }),
  });
  assertEquals(wrapped?.contents, contents);
  assertEquals(wrapped?.altText, "Schedule");
});

Deno.test("Flex message actions carry their text and other trees stay summaries", () => {
  const result = extractFlex({
    FLEX_JSON: JSON.stringify({
      type: "bubble",
      body: {
        type: "box",
        layout: "vertical",
        contents: [{
          type: "button",
          action: { type: "message", label: "Yes", text: "I will attend" },
        }],
      },
    }),
  });
  assertEquals(
    (result?.actions as { data: string }[])[0].data,
    "I will attend",
  );
  const odd = extractFlex({
    ALT_TEXT: "Card",
    FLEX_JSON: JSON.stringify({
      type: "image",
      url: "https://example.invalid",
    }),
  });
  assertEquals(odd?.contents, undefined);
  assertEquals(odd?.altText, "Card");
});
