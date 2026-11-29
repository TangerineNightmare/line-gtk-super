import { BaseStorage } from "@evex/linejs/storage";
import type { Storage } from "@evex/linejs/storage";
import { dirname, resolve } from "@std/path";
import { atomicWriteJson, ensurePrivateDir } from "./storage.ts";

type Document = Record<string, Storage["Value"]>;

/**
 * linejs session storage that replaces the file atomically (temp file + rename),
 * so a crash or power loss mid-write cannot leave a truncated JSON document and
 * lose the session. Writes to the same path are serialized.
 */
export class ProtocolStorage extends BaseStorage {
  #queue: Promise<void> = Promise.resolve();

  constructor(private readonly path: string) {
    super();
  }

  async #read(): Promise<Document> {
    let text: string;
    try {
      text = await Deno.readTextFile(this.path);
    } catch (error) {
      if (error instanceof Deno.errors.NotFound) return {};
      throw error;
    }
    if (!text.trim()) return {};
    let value: unknown;
    try {
      value = JSON.parse(text);
    } catch {
      throw new TypeError("Invalid protocol storage document");
    }
    if (!value || typeof value !== "object" || Array.isArray(value)) {
      throw new TypeError("Invalid protocol storage document");
    }
    return value as Document;
  }

  #mutate(change: (data: Document) => void): Promise<void> {
    const next = this.#queue.catch(() => {}).then(async () => {
      const data = await this.#read();
      change(data);
      await atomicWriteJson(this.path, data);
    });
    this.#queue = next;
    return next;
  }

  /** Creates an empty document when none exists yet. */
  ensure(): Promise<void> {
    const next = this.#queue.catch(() => {}).then(async () => {
      try {
        await Deno.stat(this.path);
      } catch (error) {
        if (!(error instanceof Deno.errors.NotFound)) throw error;
        await atomicWriteJson(this.path, {});
      }
    });
    this.#queue = next;
    return next;
  }

  async get(key: Storage["Key"]): Promise<Storage["Value"] | undefined> {
    await this.#queue.catch(() => {});
    return (await this.#read())[key];
  }

  async getAll(): Promise<Document> {
    await this.#queue.catch(() => {});
    return await this.#read();
  }

  set(key: Storage["Key"], value: Storage["Value"]): Promise<void> {
    return this.#mutate((data) => {
      data[key] = value;
    });
  }

  delete(key: Storage["Key"]): Promise<void> {
    return this.#mutate((data) => {
      delete data[key];
    });
  }

  clear(): Promise<void> {
    return this.#mutate((data) => {
      for (const key of Object.keys(data)) delete data[key];
    });
  }

  async migrate(storage: BaseStorage): Promise<void> {
    for (const [key, value] of Object.entries(await this.getAll())) {
      await storage.set(key, value);
    }
  }

  async flush(): Promise<void> {
    await this.#queue;
  }
}

const shared = new Map<string, ProtocolStorage>();

/** One instance per file, so separate logins never interleave writes. */
export async function openProtocolStorage(
  path: string,
): Promise<ProtocolStorage> {
  const key = resolve(path);
  let storage = shared.get(key);
  if (!storage) {
    storage = new ProtocolStorage(key);
    shared.set(key, storage);
  }
  await ensurePrivateDir(dirname(key));
  await storage.ensure();
  return storage;
}
