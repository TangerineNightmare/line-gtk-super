import { assertEquals, assertRejects } from "@std/assert";
import { boundedBody, boundedDownload } from "../src/safe_download.ts";

function stream(chunks: number[]): ReadableStream<Uint8Array> {
  return new ReadableStream({
    start(controller) {
      for (const size of chunks) controller.enqueue(new Uint8Array(size));
      controller.close();
    },
  });
}

Deno.test("boundedBody counts chunks instead of trusting headers", async () => {
  const body = new ReadableStream<Uint8Array>({
    start(controller) {
      controller.enqueue(new Uint8Array([1, 2]));
      controller.enqueue(new Uint8Array([3]));
      controller.close();
    },
  });
  assertEquals([...((await boundedBody(body, 3)) ?? [])], [1, 2, 3]);
  assertEquals(await boundedBody(stream([5, 5]), 8), null);
});

Deno.test("boundedBody rejects stalled streams and cancels them", async () => {
  let cancelled = false;
  const body = new ReadableStream<Uint8Array>({
    cancel() {
      cancelled = true;
    },
  });
  await assertRejects(() => boundedBody(body, 10, 5), Error, "timed out");
  assertEquals(cancelled, true);
});

Deno.test("boundedBody does not wait for stalled cancellation", async () => {
  const body = new ReadableStream<Uint8Array>({
    cancel() {
      return new Promise<void>(() => {});
    },
  });
  await assertRejects(() => boundedBody(body, 10, 5), Error, "timed out");
});

Deno.test("boundedBody uses one deadline across streamed chunks", async () => {
  const body = new ReadableStream<Uint8Array>({
    async start(controller) {
      for (let i = 0; i < 5; i++) {
        await new Promise((resolve) => setTimeout(resolve, 8));
        controller.enqueue(new Uint8Array([i]));
      }
      controller.close();
    },
  });
  await assertRejects(() => boundedBody(body, 10, 20), Error, "timed out");
});

Deno.test("boundedDownload keeps redirects and hosts, caps size", async () => {
  const seen: (RequestInit | undefined)[] = [];
  const fetcher = ((_url: string, init?: RequestInit) => {
    seen.push(init);
    return Promise.resolve(new Response(stream([4])));
  }) as typeof fetch;
  const ok = await boundedDownload(
    "https://example.invalid/a",
    8,
    1000,
    fetcher,
  );
  assertEquals(ok?.bytes.length, 4);
  assertEquals(seen[0]?.redirect, undefined);
  await assertRejects(
    () => boundedDownload("https://example.invalid/a", 2, 1000, fetcher),
    Error,
    "byte limit",
  );
  const missing =
    (() =>
      Promise.resolve(new Response("no", { status: 404 }))) as typeof fetch;
  assertEquals(
    await boundedDownload("https://example.invalid/a", 8, 1000, missing),
    null,
  );
});
