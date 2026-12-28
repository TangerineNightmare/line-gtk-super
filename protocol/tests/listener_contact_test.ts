import { assertEquals } from "@std/assert";
import type { Client } from "@evex/linejs";
import { createListener } from "../src/listener.ts";

Deno.test("a profile update refreshes only listed chats; a new friend may add one", () => {
  const handlers = new Map<string, (value: unknown) => unknown>();
  const owner = { base: { profile: { mid: "u-self" } } } as Client;
  owner.on = ((event: string, handler: (value: unknown) => unknown) => {
    handlers.set(event, handler);
    return owner;
  }) as never;
  owner.listen = (() => {}) as never;
  const upserts: [string, boolean | undefined][] = [];
  const listener = createListener(
    {
      getClient: () => owner,
      isListening: () => false,
      setListening: () => {},
      emitEvent: () => {},
      handleIncomingCall: () => {},
      handleCallCancel: () => {},
      handleReadReceipt: () => false,
      upsertChatFromContact: (
        mid: string,
        options?: { existingOnly?: boolean },
      ) => {
        upserts.push([mid, options?.existingOnly]);
        return Promise.resolve();
      },
    } as unknown as Parameters<typeof createListener>[0],
  );
  listener.start();
  const event = handlers.get("event")!;
  event({ type: "NOTIFIED_UPDATE_PROFILE", param1: "u-member" });
  event({ type: "NOTIFIED_ADD_CONTACT", param1: "u-friend" });
  assertEquals(upserts, [["u-member", true], ["u-friend", false]]);
});
