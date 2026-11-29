import { assertEquals, assertRejects } from "@std/assert";
import { Buffer } from "node:buffer";
import { createCipheriv, createHash, hkdfSync } from "node:crypto";
import vectors from "./fixtures/video-integrity.json" with { type: "json" };
import { BaseClient } from "@evex/linejs/base";
import { MemoryStorage } from "@evex/linejs/storage";
import { videoChunkDigests } from "../src/outgoing_media.ts";

// linejs 3.6 verifies and produces LINE's chunked video tag itself. These
// vectors were generated outside linejs (Python hashlib/hmac and OpenSSL).
const e2ee =
  new BaseClient({ device: "DESKTOPWIN", storage: new MemoryStorage() })
    .e2ee;

const key = Buffer.from(Array.from({ length: 32 }, (_, i) => i));
// HMACの正解値はPythonのhashlib/hmacとOpenSSLで生成。受信処理と計算を共有しない。
function encrypted(vector: typeof vectors[number]) {
  const plain = Buffer.from(
    Array.from({ length: vector.length }, (_, i) => (i * 17 + 3) % 256),
  );
  const keys = Buffer.from(
    hkdfSync("sha256", key, Buffer.alloc(0), "FileEncryption", 76),
  );
  const counter = Buffer.alloc(16);
  keys.copy(counter, 0, 64, 76);
  const cipher = createCipheriv("aes-256-ctr", keys.subarray(0, 32), counter);
  const ciphertext = Buffer.concat([cipher.update(plain), cipher.final()]);
  assertEquals(
    createHash("sha256").update(ciphertext).digest("hex"),
    vector.cipherSha256,
  );
  return {
    plain,
    data: Buffer.concat([ciphertext, Buffer.from(vector.tag, "hex")]),
  };
}

Deno.test("linejs decrypts videos with the chunked tag across 128 KiB boundaries", async () => {
  for (const vector of vectors) {
    const { plain, data } = encrypted(vector);
    assertEquals(await e2ee.decryptByKeyMaterial(data, key), plain);
    assertEquals(
      await e2ee.decryptByKeyMaterial(data, key.toString("base64")),
      plain,
    );
  }
});

Deno.test("linejs rejects altered videos and wrong keys", async () => {
  const { data } = encrypted(vectors[5]);
  for (const offset of [0, 131071, 131072, data.length - 33, data.length - 1]) {
    const corrupt = Buffer.from(data);
    corrupt[offset] ^= 1;
    await assertRejects(() => e2ee.decryptByKeyMaterial(corrupt, key));
  }
  await assertRejects(() =>
    e2ee.decryptByKeyMaterial(data, Buffer.alloc(32, 9))
  );
});

Deno.test("outgoing videos get the same chunked tag as the independent vectors", async () => {
  for (const vector of vectors) {
    const { plain, data } = encrypted(vector);
    const sent = await e2ee.encryptByKeyMaterial(plain, key, { chunked: true });
    assertEquals(sent.encryptedData, data);
    assertEquals(
      videoChunkDigests(data.subarray(0, -32)).length,
      Math.ceil(vector.length / 131072) * 32,
    );
  }
});
