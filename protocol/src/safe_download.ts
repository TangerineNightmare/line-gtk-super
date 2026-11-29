/** Generous: far above any photo, avatar or sticker LINE serves. */
export const IMAGE_MAX_BYTES = 64 * 1024 * 1024;
export const METADATA_MAX_BYTES = 4 * 1024 * 1024;
export const DOWNLOAD_TIMEOUT_MS = 60_000;

/**
 * Reads a body with one deadline across all chunks and a byte cap counted
 * from the data itself (Content-Length is not trusted). Returns null when the
 * cap is exceeded; rejects when the deadline passes.
 */
export async function boundedBody(
  body: ReadableStream<Uint8Array> | null,
  maxBytes: number,
  timeoutMs = DOWNLOAD_TIMEOUT_MS,
): Promise<Uint8Array | null> {
  if (!body) return new Uint8Array();
  const reader = body.getReader();
  const chunks: Uint8Array[] = [];
  let size = 0;
  let timeout: ReturnType<typeof setTimeout> | undefined;
  const deadline = new Promise<never>((_, reject) => {
    timeout = setTimeout(
      () => reject(new Error("Download timed out")),
      timeoutMs,
    );
  });
  try {
    while (true) {
      const { done, value } = await Promise.race([reader.read(), deadline]);
      if (done) break;
      size += value.byteLength;
      if (size > maxBytes) {
        void reader.cancel().catch(() => {});
        return null;
      }
      chunks.push(value);
    }
    const result = new Uint8Array(size);
    let offset = 0;
    for (const chunk of chunks) {
      result.set(chunk, offset);
      offset += chunk.byteLength;
    }
    return result;
  } catch (error) {
    void reader.cancel().catch(() => {});
    throw error;
  } finally {
    if (timeout !== undefined) clearTimeout(timeout);
    try {
      reader.releaseLock();
    } catch {
      // A stream can leave a read pending while cancellation stalls.
    }
  }
}

/**
 * Plain GET with a whole-body deadline and byte cap. Hosts and redirects are
 * left as they were, so every URL that loads today keeps loading.
 */
export async function boundedDownload(
  url: string,
  maxBytes: number,
  timeoutMs = DOWNLOAD_TIMEOUT_MS,
  fetcher: typeof fetch = (...args) => fetch(...args),
): Promise<{ response: Response; bytes: Uint8Array } | null> {
  const response = await fetcher(url, {
    signal: AbortSignal.timeout(timeoutMs),
  });
  if (!response.ok) {
    void response.body?.cancel().catch(() => {});
    return null;
  }
  const bytes = await boundedBody(response.body, maxBytes, timeoutMs);
  if (!bytes) throw new Error("Download exceeds byte limit");
  return { response, bytes };
}
