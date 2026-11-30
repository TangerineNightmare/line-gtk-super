import type { Client } from "@evex/linejs";
import type {
  IncomingAudioCall,
  PlanetEndReason,
  PlanetIncomingIdentity,
} from "@evex/linejs/call";
import { join } from "@std/path";
import type { LineDevice } from "./auth.ts";
import { readPrivateTextFile, writePrivateTextFile } from "./storage.ts";

type Json = Record<string, unknown>;

export type IncomingWatchHandle = {
  ended: Promise<PlanetEndReason>;
  accept: () => Promise<{ mediaReady?: boolean }>;
  transport: NonNullable<ActiveCall["transport"]>;
  /** ユーザーが明示的に拒否したときだけ REL_REQ を送って閉じる。 */
  decline: () => Promise<void>;
  /** リモート解放済みソケットの後始末（remoteReleased なので REL_REQ を送らない）。 */
  closeAfterRemote: () => Promise<void>;
};

export type IncomingWatcher = (
  audio: IncomingAudioCall,
  signal: AbortSignal,
) => Promise<IncomingWatchHandle>;

type CallRuntime = {
  getClient: () => Client | null;
  loadAuthDevice: () => Promise<LineDevice>;
  emitEvent: (event: string, payload?: Json) => void;
  ok: (id: number | string | null, result?: unknown) => void;
  fail: (id: number | string | null, error: string) => void;
  dataDir?: string;
  watchIncomingAudio?: IncomingWatcher;
  incomingTimeoutMs?: number;
};

let runtime: CallRuntime;

export function configureCallRuntime(next: CallRuntime) {
  runtime = next;
}

function emitEvent(event: string, payload: Json = {}) {
  runtime.emitEvent(event, payload);
}

function ok(id: number | string | null, result: unknown = {}) {
  runtime.ok(id, result);
}

function fail(id: number | string | null, error: string) {
  runtime.fail(id, error);
}

async function loadAuthDevice() {
  return await runtime.loadAuthDevice();
}

function readEnv(name: string): string | undefined {
  try {
    return Deno.env.get(name);
  } catch {
    return undefined;
  }
}

const LINE_CALL_DEVNAME = readEnv("LINE_CALL_DEVNAME")?.trim() || "";
const LINE_CALL_DEVICE_INFO = readEnv("LINE_CALL_DEVICE_INFO")?.trim() ||
  `ANDROID\t${readEnv("LINE_VERSION")?.trim() || "26.6.2"}\tAndroid OS\t16`;
const LINE_CALL_OPUS_SIGNAL = (() => {
  const value = readEnv("LINE_CALL_OPUS_SIGNAL")?.trim() || "music";
  return value === "auto" || value === "voice" || value === "music"
    ? value
    : "music";
})();

type ActiveCall = {
  id: string;
  peer: string;
  direction: "out" | "in";
  route?: unknown;
  localMid?: string;
  transport?: {
    connect: (opts: { route: unknown }) => Promise<void>;
    inviteDetailed?: (opts: { to: string }) => Promise<unknown>;
    waitForAnswerDetailed?: (opts?: {
      timeoutMs?: number;
      autoConnRsp?: boolean;
    }) => Promise<{ mediaReady?: boolean }>;
    close: () => Promise<void>;
    send: (
      payload: Uint8Array,
      opts?: { timestampStep?: number },
    ) => Promise<void>;
    receive: () => AsyncIterable<Uint8Array>;
  };
  stopAudio?: () => void;
  aborted: boolean;
};

type IncomingOffer = {
  callId: string;
  token: string;
  from: string;
  kind: string;
  audio?: IncomingAudioCall;
  generation: number;
  timer?: ReturnType<typeof setTimeout>;
  verifyAbort?: AbortController;
  watch?: IncomingWatchHandle;
  verified: boolean;
};

const DEFAULT_INCOMING_TIMEOUT_MS = 65_000;
let activeCall: ActiveCall | null = null;
let incomingOffer: IncomingOffer | null = null;
let incomingGeneration = 0;
let callAudioInput = readEnv("LINE_GTK_AUDIO_INPUT")?.trim() || "default";
let callAudioOutput = readEnv("LINE_GTK_AUDIO_OUTPUT")?.trim() || "default";

export function setCallAudioDevices(input?: string, output?: string) {
  if (input && input.trim()) callAudioInput = input.trim();
  if (output && output.trim()) callAudioOutput = output.trim();
  if (!callAudioInput) callAudioInput = "default";
  if (!callAudioOutput) callAudioOutput = "default";
}

export function setCallGains(micGain?: unknown, spkGain?: unknown) {
  if (micGain !== undefined) {
    callAudioCtl.micGain = clampGain(micGain, callAudioCtl.micGain);
  }
  if (spkGain !== undefined) {
    callAudioCtl.spkGain = clampGain(spkGain, callAudioCtl.spkGain);
  }
}

/** Android PLANET defaults from https://linejs.evex.land/docs/call */
function planetDeviceInfo() {
  return LINE_CALL_DEVICE_INFO;
}

const callAudioCtl = {
  muted: false,
  deafened: false,
  micGain: 1,
  spkGain: 1,
};

function resetCallAudioCtl() {
  callAudioCtl.muted = false;
  callAudioCtl.deafened = false;
  // keep last gains across calls
}

function clampGain(v: unknown, fallback = 1): number {
  const n = typeof v === "number" ? v : Number(v);
  if (!Number.isFinite(n)) return fallback;
  return Math.min(2.5, Math.max(0, n));
}

function applyPcmGain(samples: Int16Array, gain: number): Int16Array {
  if (gain === 1) return samples;
  const out = new Int16Array(samples.length);
  for (let i = 0; i < samples.length; i++) {
    const v = Math.round(samples[i]! * gain);
    out[i] = v < -32768 ? -32768 : v > 32767 ? 32767 : v;
  }
  return out;
}

let lastDecryptFailLog = 0;
let decryptFailCount = 0;

/** Call tracing — set LINE_CALL_DEBUG=0 to quiet noisy packet spam. */
const CALL_DEBUG_VERBOSE = readEnv("LINE_CALL_DEBUG")?.trim() !== "0";

function callLog(stage: string, detail?: Record<string, unknown>) {
  if (detail) console.error(`[call] ${stage}`, detail);
  else console.error(`[call] ${stage}`);
}

function summarizeRoute(route: unknown): Record<string, unknown> {
  const r = route as Record<string, unknown>;
  return {
    fakeCall: r.fakeCall,
    fromToken: typeof r.fromToken === "string"
      ? `${r.fromToken.slice(0, 4)}…`
      : r.fromToken,
    voipAddress: r.voipAddress ?? r.cscfHost,
    voipUdpPort: r.voipUdpPort ?? r.cscfPort,
    fromZone: r.fromZone ?? r.iZone,
    toZone: r.toZone ?? r.rZone,
    callFlowType: r.callFlowType,
  };
}

const noisyCallDebugTypes = new Set([
  "recv",
  "send",
  "decrypt_ok",
  "plain_shape",
  "cc_shape",
  "mc_shape",
  "raw_plain",
  "rtp_recv",
  "planet_msg",
  "send_planet_msg",
]);
let lastNoisyCallDebug = 0;
let noisyCallDebugSuppressed = 0;

function logTransportDebug(
  ev: Record<string, unknown>,
  extras?: Record<string, unknown>,
) {
  const type = String(ev.type ?? "");
  if (noisyCallDebugTypes.has(type)) {
    if (!CALL_DEBUG_VERBOSE) return;
    const now = Date.now();
    noisyCallDebugSuppressed++;
    if (now - lastNoisyCallDebug < 1500) return;
    console.error("[call debug]", {
      ...ev,
      ...extras,
      noisySuppressed: Math.max(0, noisyCallDebugSuppressed - 1),
    });
    lastNoisyCallDebug = now;
    noisyCallDebugSuppressed = 0;
    return;
  }
  console.error("[call debug]", extras ? { ...ev, ...extras } : ev);
}

export async function doCallStart(id: number | string | null, peerMid: string) {
  const client = runtime.getClient();
  callLog("start requested", {
    peerMid,
    device: await loadAuthDevice(),
    hasClient: !!client,
    activeCall: !!activeCall,
  });
  if (!client) {
    callLog("reject not_logged_in");
    fail(id, "not_logged_in");
    return;
  }
  const device = await loadAuthDevice();
  if (device === "DESKTOPWIN") {
    callLog("reject relogin_android_required", { device });
    fail(id, "relogin_android_required");
    return;
  }
  if (!peerMid.startsWith("u")) {
    callLog("reject voice_call_dm_only", { peerMid });
    fail(id, "voice_call_dm_only");
    return;
  }
  if (activeCall) {
    callLog("reject call_already_active", {
      peer: activeCall.peer,
      id: activeCall.id,
      aborted: activeCall.aborted,
    });
    fail(id, "call_already_active");
    return;
  }

  const callId = `out-${Date.now()}`;
  if (id != null) ok(id, { callId, peer: peerMid, state: "starting" });
  emitEvent("call_state", { callId, peer: peerMid, state: "acquiring" });

  const localMid = client.base.profile?.mid;
  if (!localMid) {
    callLog("fail profile not ready");
    emitEvent("call_state", {
      callId,
      peer: peerMid,
      state: "failed",
      error: "profile not ready",
    });
    return;
  }

  activeCall = {
    id: callId,
    peer: peerMid,
    direction: "out",
    localMid,
    aborted: false,
  };
  const call = activeCall;

  try {
    callLog("import PlanetTransport…");
    // Upstream transport: answers the peer's CONN_REQ with a reply header,
    // without which the callee never gets our audio and times out.
    const { PlanetTransport } = await import("@evex/linejs/call");
    const { opusCodecFactory } = await import("../vendor/linejs-call/entry.ts");
    callLog("import ok");

    callLog("acquireRoute…", {
      peerMid,
      fromEnvInfo: LINE_CALL_DEVNAME || "(none)",
      deviceInfo: planetDeviceInfo(),
    });
    const route = await client.call.acquireRoute({
      to: peerMid,
      callType: "AUDIO",
      ...(LINE_CALL_DEVNAME
        ? { fromEnvInfo: { devname: LINE_CALL_DEVNAME } }
        : {}),
    });
    callLog("acquireRoute ok", summarizeRoute(route));
    if (call.aborted || activeCall !== call) {
      callLog("aborted during acquireRoute");
      return;
    }
    const fakeCall = !!(route as { fakeCall?: boolean }).fakeCall;
    if (fakeCall) {
      throw new Error(
        "LINE returned fakeCall=true — peer will not ring (account/device/push blocked, or try again later)",
      );
    }
    call.route = route;

    let mediaSendCount = 0;
    let mediaRecvCount = 0;
    let lastMediaSendLog = 0;
    const transport = new PlanetTransport({
      localMid,
      timeoutMs: 10_000,
      mediaKeyMode: "audio-reverse-stage",
      deviceInfo: planetDeviceInfo(),
      debug: (ev: Record<string, unknown>) => {
        if (ev.type === "rel_req") {
          const phrase = String(ev.relPhrase ?? "");
          callLog("inbound REL_REQ", {
            relCode: ev.relCode,
            relPhrase: ev.relPhrase,
            releaser: ev.releaser,
            userRelCode: ev.userRelCode,
            mediaSendCount,
            mediaRecvCount,
          });
          // Server push failure — show as failed, not a quiet hangup.
          if (
            Number(ev.relCode) === 205 ||
            phrase.includes("406") ||
            phrase.includes("Not Acceptable") ||
            phrase.includes("PUSH")
          ) {
            emitEvent("call_state", {
              callId: call.id,
              peer: call.peer,
              state: "failed",
              error: phrase || `REL ${ev.relCode}`,
            });
          }
          queueMicrotask(() => {
            void endActiveCall({ silent: true });
          });
          return;
        }
        if (ev.type === "media_send") {
          mediaSendCount++;
          const now = Date.now();
          if (mediaSendCount === 1 || now - lastMediaSendLog > 5000) {
            logTransportDebug({
              type: "media_send",
              count: mediaSendCount,
              payloadBytes: ev.payloadBytes,
              seq: ev.seq,
            });
            lastMediaSendLog = now;
          }
          return;
        }
        if (ev.type === "media_recv") {
          tapMediaRecv(ev);
          mediaRecvCount++;
          if (mediaRecvCount === 1 || mediaRecvCount % 50 === 0) {
            logTransportDebug({
              type: "media_recv",
              count: mediaRecvCount,
              payloadBytes: ev.payloadBytes,
              mediaKeyMode: ev.mediaKeyMode,
              payloadType: ev.payloadType,
            });
          }
          return;
        }
        if (ev.type === "media_decrypt_fail") {
          decryptFailCount++;
          const now = Date.now();
          if (now - lastDecryptFailLog > 2500) {
            logTransportDebug({
              ...ev,
              suppressed: Math.max(0, decryptFailCount - 1),
              mediaSendCount,
              mediaRecvCount,
            });
            lastDecryptFailLog = now;
            decryptFailCount = 0;
          }
          return;
        }
        logTransportDebug(ev, { mediaSendCount, mediaRecvCount });
      },
    });
    call.transport = transport as unknown as NonNullable<
      ActiveCall["transport"]
    >;

    if (call.aborted) {
      callLog("aborted before connect");
      await transport.close().catch(() => {});
      return;
    }

    callLog("connect…");
    await transport.connect({ route });
    callLog("connect ok");
    if (call.aborted || activeCall !== call) {
      callLog("aborted after connect");
      await transport.close().catch(() => {});
      return;
    }

    emitEvent("call_state", { callId, peer: peerMid, state: "ringing" });

    if (call.aborted || activeCall !== call) {
      callLog("aborted before invite");
      await transport.close().catch(() => {});
      return;
    }

    callLog("inviteDetailed (SETUP)…");
    try {
      await transport.inviteDetailed({ to: peerMid });
      callLog("inviteDetailed ok — peer should ring");
    } catch (e) {
      if (call.aborted) {
        callLog("invite stopped after hangup", {
          err: e instanceof Error ? e.message : String(e),
        });
        return;
      }
      throw e;
    }
    if (call.aborted || activeCall !== call) {
      callLog("aborted after invite");
      await transport.close().catch(() => {});
      return;
    }

    callLog("waitForAnswer…");
    let answer: { mediaReady?: boolean };
    try {
      answer = await transport.waitForAnswerDetailed({
        timeoutMs: 60_000,
        autoConnRsp: true,
      });
    } catch (e) {
      if (call.aborted) {
        callLog("wait-for-answer stopped after hangup", {
          err: e instanceof Error ? e.message : String(e),
        });
        return;
      }
      throw e;
    }
    callLog("answer", { mediaReady: answer.mediaReady });
    if (call.aborted || activeCall !== call) {
      callLog("aborted after answer");
      await transport.close().catch(() => {});
      return;
    }
    if (!answer.mediaReady) {
      throw new Error(
        "answered without media — often LINE error 103 (unofficial client blocked)",
      );
    }

    emitEvent("call_state", { callId, peer: peerMid, state: "connected" });
    callLog("starting audio I/O");
    call.stopAudio = await startCallAudioIO(
      transport,
      opusCodecFactory as unknown as Parameters<typeof startCallAudioIO>[1],
    );
    callLog("audio I/O running");
  } catch (e) {
    const raw = e instanceof Error ? e.message : String(e);
    if (call.aborted) {
      callLog("aborted:", { err: raw });
      return;
    }
    const lower = raw.toLowerCase();
    const msg = lower.includes("fakecall") ||
        lower.includes("103") ||
        lower.includes("406") ||
        lower.includes("timeout") ||
        lower.includes("media") ||
        lower.includes("denied") ||
        lower.includes("reject")
      ? raw
      : raw;
    callLog("FAILED", { err: msg });
    emitEvent("call_state", {
      callId,
      peer: peerMid,
      state: "failed",
      error: msg,
    });
    await endActiveCall({ silent: true });
  }
}

/** Best-effort REL when hangup happens after acquireRoute (no re-invite — that re-rings). */
async function cancelRouteRing(
  peerMid: string,
  localMid: string,
  route: unknown,
) {
  void peerMid;
  try {
    const { PlanetTransport } = await import("@evex/linejs/call");
    const transport = new PlanetTransport({
      localMid,
      timeoutMs: 8_000,
      mediaKeyMode: "audio-reverse-stage",
      deviceInfo: planetDeviceInfo(),
    });
    await transport.connect({ route: route as never });
    await transport.close();
  } catch (e) {
    console.error("[call cancel]", e);
  }
}

function clearOfferTimer(offer: IncomingOffer | null) {
  if (offer?.timer !== undefined) {
    clearTimeout(offer.timer);
    offer.timer = undefined;
  }
}

function abortUnverifiedWatch(offer: IncomingOffer | null) {
  // VERIFY 完了前のみ abort する（完了後に abort すると REL_REQ が送られ他端末通話に影響し得る）。
  if (offer && !offer.verified) {
    offer.verifyAbort?.abort();
  }
  if (offer) offer.verifyAbort = undefined;
}

async function loadOrCreateCallDeviceId(): Promise<string> {
  const path = runtime.dataDir
    ? join(runtime.dataDir, "call-device-id.txt")
    : null;
  if (path) {
    try {
      const existing = (await readPrivateTextFile(path)).trim();
      if (/^[A-Za-z0-9+/]{43}=$/.test(existing)) return existing;
    } catch { /* generate new */ }
  }
  const bytes = new Uint8Array(32);
  crypto.getRandomValues(bytes);
  let binary = "";
  for (const b of bytes) binary += String.fromCharCode(b);
  const deviceId = btoa(binary);
  if (path) {
    try {
      await writePrivateTextFile(path, deviceId);
    } catch (e) {
      callLog("failed to persist call-device-id", {
        err: e instanceof Error ? e.message : String(e),
      });
    }
  }
  return deviceId;
}

async function defaultWatchIncomingAudio(
  audio: IncomingAudioCall,
  signal: AbortSignal,
): Promise<IncomingWatchHandle> {
  const client = runtime.getClient();
  if (!client) throw new Error("not_logged_in");
  const localMid = client.base.profile?.mid ?? "";
  if (!localMid) throw new Error("profile_not_ready");
  const { PlanetTransport, defaultCallFromEnvInfo } = await import(
    "@evex/linejs/call"
  );
  const details = client.base.deviceDetails;
  const deviceId = await loadOrCreateCallDeviceId();
  const identity: PlanetIncomingIdentity = {
    deviceId,
    userAgent: {
      osName: details.systemName,
      osVersion: details.systemVersion,
      deviceName: defaultCallFromEnvInfo(details).devname,
      appReleaseInfo: [
        details.device,
        details.appVersion,
        details.systemName,
        details.systemVersion,
      ].join("\t"),
    },
  };
  const transport = new PlanetTransport({
    localMid,
    timeoutMs: 10_000,
    keepaliveIntervalMs: 10_000,
    debug: tapMediaRecv,
  });
  try {
    await transport.connect({ route: audio.route });
    signal.throwIfAborted();
    await transport.verifyIncomingDetailed(audio, identity, signal);
  } catch (error) {
    await transport.close().catch(() => {});
    throw error;
  }
  return {
    ended: transport.ended,
    accept: () => transport.acceptIncomingDetailed(),
    transport: transport as unknown as NonNullable<ActiveCall["transport"]>,
    decline: () => transport.close(),
    closeAfterRemote: () => transport.close(),
  };
}

function dismissIncomingOffer(offer: IncomingOffer, reason: string) {
  if (incomingOffer !== offer) return;
  incomingOffer = null;
  clearOfferTimer(offer);
  abortUnverifiedWatch(offer);
  emitEvent("call_canceled", {
    callId: offer.callId,
    from: offer.from,
    reason,
  });
}

function startIncomingAudioWatch(
  offer: IncomingOffer,
  audio: IncomingAudioCall,
) {
  const watcher = runtime.watchIncomingAudio ?? defaultWatchIncomingAudio;
  const controller = new AbortController();
  offer.verifyAbort = controller;
  void (async () => {
    try {
      const handle = await watcher(audio, controller.signal);
      if (incomingOffer !== offer) {
        // 既に別イベントで終了済み。リモート解放後にのみ安全に閉じる。
        void handle.ended
          .then(() => handle.closeAfterRemote())
          .catch(() => {});
        return;
      }
      offer.verified = true;
      offer.verifyAbort = undefined;
      offer.watch = handle;
      callLog("incoming audio verified (watching remote release)", {
        callId: offer.callId,
        from: offer.from,
      });
      const reason = await handle.ended;
      if (reason.by === "remote") {
        callLog("incoming call released remotely", {
          callId: offer.callId,
          from: offer.from,
          relCode: reason.relCode,
          releaser: reason.releaser,
        });
        await handle.closeAfterRemote().catch(() => {});
        dismissIncomingOffer(offer, "handled_elsewhere");
      }
    } catch (error) {
      if (controller.signal.aborted) return;
      const message = error instanceof Error ? error.message : String(error);
      callLog("incoming audio watch ended", {
        callId: offer.callId,
        from: offer.from,
        err: message,
      });
      if (
        incomingOffer === offer &&
        /VERIFY rejected|already handled/i.test(message)
      ) {
        dismissIncomingOffer(offer, "handled_elsewhere");
      }
    }
  })();
}

export async function doCallAnswer(id: number | string | null) {
  const client = runtime.getClient();
  if (!client) {
    fail(id, "not_logged_in");
    return;
  }
  const offer = incomingOffer;
  if (!offer) {
    fail(id, "no_incoming_call");
    return;
  }
  if (activeCall) {
    fail(id, "call_already_active");
    return;
  }
  incomingOffer = null;
  clearOfferTimer(offer);
  abortUnverifiedWatch(offer);

  // VERIFY 済みの着信セッションがあればそのまま PLANET で応答する。
  if (offer.watch && client.base.profile?.mid) {
    const watch = offer.watch;
    const call: ActiveCall = {
      id: offer.callId || `in-${Date.now()}`,
      peer: offer.from,
      direction: "in",
      localMid: client.base.profile.mid,
      transport: watch.transport,
      aborted: false,
    };
    activeCall = call;
    ok(id, { answering: true, peer: offer.from, callId: call.id });
    emitEvent("call_state", {
      callId: call.id,
      peer: offer.from,
      state: "connecting",
    });
    try {
      const answer = await watch.accept();
      if (call.aborted || activeCall !== call) {
        await watch.decline().catch(() => {});
        return;
      }
      if (!answer.mediaReady) {
        throw new Error("incoming answer without media");
      }
      const { opusCodecFactory } = await import(
        "../vendor/linejs-call/entry.ts"
      );
      emitEvent("call_state", {
        callId: call.id,
        peer: offer.from,
        state: "connected",
      });
      call.stopAudio = await startCallAudioIO(
        watch.transport,
        opusCodecFactory as unknown as Parameters<typeof startCallAudioIO>[1],
      );
      void watch.ended
        .then((reason) => {
          if (reason.by === "remote" && activeCall === call) {
            void endActiveCall();
          }
        })
        .catch(() => {});
      return;
    } catch (error) {
      callLog("native incoming answer failed, falling back to outgoing", {
        err: error instanceof Error ? error.message : String(error),
      });
      if (activeCall === call) activeCall = null;
      await watch.decline().catch(() => {});
    }
  }

  ok(id, { answering: true, peer: offer.from, callId: offer.callId });
  await doCallStart(null, offer.from);
}

export async function doCallDecline(id: number | string | null) {
  const client = runtime.getClient();
  const offer = incomingOffer;
  incomingOffer = null;
  clearOfferTimer(offer);
  abortUnverifiedWatch(offer);
  if (offer?.watch) {
    await offer.watch.decline().catch((e) => {
      console.error("[call decline watch]", e);
    });
    emitEvent("call_state", {
      callId: offer.callId,
      peer: offer.from,
      state: "ended",
    });
  } else if (offer && client?.base.profile?.mid) {
    // Try to tear down any server-side ring by acquiring+REL quickly.
    try {
      const route = await client.call.acquireRoute({
        to: offer.from,
        callType: "AUDIO",
      });
      await cancelRouteRing(offer.from, client.base.profile.mid, route);
    } catch (e) {
      console.error("[call decline]", e);
    }
    emitEvent("call_state", {
      callId: offer.callId,
      peer: offer.from,
      state: "ended",
    });
  }
  ok(id, { declined: true });
}

/** RTP payload type of LINE call audio (media_configured reports 96). */
export const LINE_AUDIO_PAYLOAD_TYPE = 96;

/**
 * Header info for the packet a transport is about to yield, set from its debug
 * hook. Both transports emit `media_recv` synchronously right before yielding
 * that packet's payload, so the receive loop reads the matching header.
 */
let lastMediaRecv: { payloadType?: number } = {};

export function tapMediaRecv(ev: Record<string, unknown>) {
  if (ev.type !== "media_recv") return;
  lastMediaRecv = {
    payloadType: typeof ev.payloadType === "number"
      ? ev.payloadType
      : undefined,
  };
}

/**
 * Whether a received call payload should go to the Opus decoder. LINE sends
 * data-channel packets (PT 98) on the same stream; decoded as Opus they are
 * bursts of noise. Without a known payload type, fall back to a size guess.
 */
export function classifyCallPayload(
  bytes: number,
  payloadType: number | undefined,
): "audio" | "other" {
  if (payloadType !== undefined) {
    return payloadType === LINE_AUDIO_PAYLOAD_TYPE && bytes >= 3
      ? "audio"
      : "other";
  }
  return bytes >= 10 && bytes <= 1500 ? "audio" : "other";
}

/**
 * Playout buffer for received call audio: frames of any length go in, fixed
 * ticks come out. It waits for `prebuffer` samples before playing, returns
 * silence and refills on underrun, and drops the oldest audio beyond `max`.
 */
export class CallPlayoutBuffer {
  #frames: Int16Array[] = [];
  #head = 0;
  #samples = 0;
  #playing = false;
  underruns = 0;
  overflows = 0;

  constructor(readonly prebuffer: number, readonly max: number) {}

  get buffered(): number {
    return this.#samples;
  }

  push(frame: Int16Array) {
    this.#frames.push(frame);
    this.#samples += frame.length;
    while (this.#samples > this.max && this.#frames.length > 1) {
      this.#samples -= this.#frames[0].length - this.#head;
      this.#frames.shift();
      this.#head = 0;
      this.overflows++;
    }
  }

  take(count: number): Int16Array {
    const out = new Int16Array(count);
    if (!this.#playing) {
      if (this.#samples < this.prebuffer) return out;
      this.#playing = true;
    }
    let filled = 0;
    while (filled < count && this.#frames.length) {
      const head = this.#frames[0];
      const n = Math.min(count - filled, head.length - this.#head);
      out.set(head.subarray(this.#head, this.#head + n), filled);
      filled += n;
      this.#head += n;
      this.#samples -= n;
      if (this.#head >= head.length) {
        this.#frames.shift();
        this.#head = 0;
      }
    }
    if (filled < count) {
      this.underruns++;
      this.#playing = false;
    }
    return out;
  }
}

/** Opus TOC byte (RFC 6716 §3.1): mode, frame duration and frame-count code. */
export function describeOpusToc(toc: number) {
  const config = toc >> 3;
  const mode = config < 12 ? "silk" : config < 16 ? "hybrid" : "celt";
  const silkMs = [10, 20, 40, 60];
  const hybridMs = [10, 20];
  const celtMs = [2.5, 5, 10, 20];
  const frameMs = mode === "silk"
    ? silkMs[config % 4]
    : mode === "hybrid"
    ? hybridMs[config % 2]
    : celtMs[config % 4];
  return `${mode}/${frameMs}ms/c${toc & 3}${toc & 4 ? "/st" : ""}`;
}

function hexHead(bytes: Uint8Array, count: number): string {
  return [...bytes.subarray(0, count)]
    .map((b) => b.toString(16).padStart(2, "0"))
    .join(" ");
}

/**
 * Decode one received LINE PLANET audio payload. The phone sends a header byte
 * (it varies: 0x10, 0x18, 0x20, 0x40, ...) before the Opus packet, and a second
 * one where it switches Opus bandwidth. Never decode from offset 0: the header
 * byte read as an Opus TOC decodes to valid-looking noise.
 */
export function decodePlanetAudio<T extends { samples: Int16Array }>(
  raw: Uint8Array,
  decode: (packet: Uint8Array) => T | null,
): { frame: T; offset: number } | null {
  for (const offset of [1, 2]) {
    if (raw.length - offset < 1) break;
    try {
      const frame = decode(raw.subarray(offset));
      if (frame?.samples?.length) return { frame, offset };
    } catch {
      /* not an Opus packet at this offset */
    }
  }
  return null;
}

type CallAudioStats = {
  audio: number;
  nonAudio: number;
  decodeFail: number;
  badSize: number;
  sizes: Map<number, number>;
};

function newCallAudioStats(): CallAudioStats {
  return {
    audio: 0,
    nonAudio: 0,
    decodeFail: 0,
    badSize: 0,
    sizes: new Map(),
  };
}

export function summarizeCallAudioStats(
  stats: CallAudioStats,
  sampleRate: number,
) {
  const frames: Record<string, number> = {};
  for (const [samples, count] of [...stats.sizes].sort((x, y) => x[0] - y[0])) {
    frames[`${(samples * 1000) / sampleRate}ms`] = count;
  }
  return {
    audio: stats.audio,
    nonAudio: stats.nonAudio,
    decodeFail: stats.decodeFail,
    badSize: stats.badSize,
    frames,
  };
}

async function startCallAudioIO(
  transport: {
    send: (
      payload: Uint8Array,
      opts?: { timestampStep?: number },
    ) => Promise<void>;
    receive: () => AsyncIterable<Uint8Array>;
  },
  opusCodecFactory: () => Promise<{
    newEncoder: (o: Record<string, unknown>) => {
      encode: (o: {
        samples: Int16Array;
        sampleRate: number;
        channels: number;
      }) => Uint8Array | null;
      close?: () => void;
    };
    newDecoder: (o: Record<string, unknown>) => {
      decode: (packet: Uint8Array) => {
        samples: Int16Array;
        sampleRate: number;
        channels: number;
      } | null;
      close?: () => void;
    };
  }>,
): Promise<() => void> {
  const SAMPLE_RATE = 48_000;
  const frameMs = 20;
  const frameSamples = Math.floor((SAMPLE_RATE * frameMs) / 1000);
  const bytesPerFrame = frameSamples * 2;
  let stopped = false;

  const micDev = callAudioInput || "default";
  const spkDev = callAudioOutput || "default";

  const spawnMic = () =>
    new Deno.Command("ffmpeg", {
      args: [
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "pulse",
        "-fragment_size",
        String(bytesPerFrame),
        "-i",
        micDev,
        "-ac",
        "1",
        "-ar",
        String(SAMPLE_RATE),
        "-f",
        "s16le",
        "pipe:1",
      ],
      stdout: "piped",
      stderr: "piped",
    }).spawn();

  const spawnSpeaker = () =>
    new Deno.Command("ffmpeg", {
      args: [
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "s16le",
        "-ar",
        String(SAMPLE_RATE),
        "-ac",
        "1",
        "-i",
        "pipe:0",
        "-f",
        "pulse",
        // Pulse's default buffer adds up to ~2 s of playout delay.
        "-buffer_duration",
        "100",
        spkDev,
      ],
      stdin: "piped",
      stdout: "null",
      stderr: "piped",
    }).spawn();

  let mic = spawnMic();
  let speaker = spawnSpeaker();

  const codec = await opusCodecFactory();
  // Match example/call_on_command.ts defaults (signal=music, vbr=false, no bitrate).
  const encoder = codec.newEncoder({
    sampleRate: SAMPLE_RATE,
    channels: 1,
    frameDurationMs: frameMs,
    signal: LINE_CALL_OPUS_SIGNAL,
    vbr: false,
  });
  const decoder = codec.newDecoder({
    sampleRate: SAMPLE_RATE,
    channels: 1,
  });

  let micReader = mic.stdout.getReader();
  let spkWriter = speaker.stdin.getWriter();
  let pending = new Uint8Array(0);
  let lastMicAt = Date.now();
  // Wall-clock pacing like the official example (await sleep(frameMs)).
  // ffmpeg/Pulse often delivers buffered bursts; flooding RTP makes mobile hang up.
  let nextSendAt = performance.now();
  let sendLock: Promise<void> = Promise.resolve();

  const sleepMs = (ms: number) =>
    new Promise<void>((r) => setTimeout(r, Math.max(0, ms)));

  async function sendPcmFrame(samples: Int16Array) {
    let pcm = callAudioCtl.muted ? new Int16Array(frameSamples) : samples;
    pcm = applyPcmGain(pcm, callAudioCtl.micGain);
    const packet = encoder.encode({
      samples: pcm,
      sampleRate: SAMPLE_RATE,
      channels: 1,
    });
    if (!packet) return;
    const payload = new Uint8Array(1 + packet.length);
    payload[0] = 0x00;
    payload.set(packet, 1);
    const now = performance.now();
    const wait = nextSendAt - now;
    if (wait > 1) await sleepMs(wait);
    nextSendAt = Math.max(performance.now(), nextSendAt) + frameMs;
    lastMicAt = Date.now();
    await transport.send(payload, { timestampStep: frameSamples });
  }

  function enqueuePcmFrame(samples: Int16Array) {
    sendLock = sendLock
      .then(() => sendPcmFrame(samples))
      .catch((e) => {
        if (!stopped) console.error("[call send]", e);
      });
    return sendLock;
  }

  function tryDecodeOpus(raw: Uint8Array) {
    if (raw.length < 2) return null;
    return decodePlanetAudio(raw, (packet) => decoder.decode(packet));
  }

  // Diagnostics: first few packets, then only the first decode failures.
  let shapeSeen = 0;
  let shapeFailLogged = 0;
  function logAudioShape(
    raw: Uint8Array,
    decoded: { frame: { samples: Int16Array }; offset: number } | null,
  ) {
    shapeSeen++;
    if (shapeSeen > 3) {
      if (decoded || shapeFailLogged >= 10) return;
      shapeFailLogged++;
    }
    console.error("[call audio shape]", {
      n: shapeSeen,
      len: raw.length,
      head: hexHead(raw, 12),
      toc: [0, 1, 2, 3].map((o) =>
        o < raw.length ? describeOpusToc(raw[o]) : "-"
      ),
      decodedOffset: decoded?.offset,
      decodedMs: decoded
        ? (decoded.frame.samples.length * 1000) / SAMPLE_RATE
        : undefined,
    });
  }

  // Keep RTP alive even if Pulse mic hiccups — peer hangs up if media stops.
  const keepalive = setInterval(() => {
    if (stopped) return;
    if (Date.now() - lastMicAt < frameMs * 2) return;
    void enqueuePcmFrame(new Int16Array(frameSamples));
  }, frameMs);

  // Mic → Opus → LINE (restart ffmpeg if Pulse drops)
  (async () => {
    while (!stopped) {
      try {
        while (!stopped) {
          const { value, done } = await micReader.read();
          if (done || !value) break;
          const merged = new Uint8Array(pending.length + value.length);
          merged.set(pending, 0);
          merged.set(value, pending.length);
          pending = merged;
          while (pending.length >= bytesPerFrame && !stopped) {
            const slice = pending.subarray(0, bytesPerFrame);
            pending = pending.subarray(bytesPerFrame);
            const samples = new Int16Array(
              slice.buffer,
              slice.byteOffset,
              frameSamples,
            );
            // Copy: slice views the growing buffer until paced send runs.
            await enqueuePcmFrame(new Int16Array(samples));
          }
        }
      } catch (e) {
        if (!stopped) console.error("[call mic]", e);
      }
      if (stopped) break;
      console.error("[call mic] capture ended — restarting ffmpeg");
      try {
        mic.kill("SIGTERM");
      } catch { /* ignore */ }
      await sleepMs(200);
      if (stopped) break;
      try {
        mic = spawnMic();
        micReader = mic.stdout.getReader();
        pending = new Uint8Array(0);
      } catch (e) {
        console.error("[call mic restart]", e);
        await sleepMs(500);
      }
    }
    try {
      encoder.close?.();
    } catch { /* ignore */ }
  })();

  // LINE → Opus → playout buffer → speaker.
  // Phones send 20–60 ms Opus frames with network jitter. Decoded PCM goes into
  // a small playout buffer, and a paced writer feeds Pulse 20 ms at a time,
  // playing silence on underrun instead of stalling or bursting.
  const prebufferSamples = frameSamples * 4; // 80 ms
  const maxBufferSamples = frameSamples * 15; // 300 ms
  const maxFrameSamples = (SAMPLE_RATE * 120) / 1000;
  const playout = new CallPlayoutBuffer(prebufferSamples, maxBufferSamples);
  const stats = newCallAudioStats();
  let statsAt = performance.now();

  function logAudioStats() {
    const now = performance.now();
    if (now - statsAt < 30_000) return;
    statsAt = now;
    console.error("[call audio]", {
      ...summarizeCallAudioStats(stats, SAMPLE_RATE),
      underrun: playout.underruns,
      overflow: playout.overflows,
      bufferedMs: Math.round((playout.buffered * 1000) / SAMPLE_RATE),
    });
    Object.assign(stats, newCallAudioStats());
    playout.underruns = 0;
    playout.overflows = 0;
  }

  async function writeSpeaker(bytes: Uint8Array) {
    try {
      await spkWriter.write(bytes);
    } catch (e) {
      if (stopped) return;
      console.error("[call speaker] pulse write failed — restarting", e);
      try {
        speaker.kill("SIGTERM");
      } catch { /* ignore */ }
      await sleepMs(150);
      if (stopped) return;
      speaker = spawnSpeaker();
      spkWriter = speaker.stdin.getWriter();
      await spkWriter.write(bytes).catch(() => {});
    }
  }

  // Paced writer. A little silence up front gives Pulse slack for timer jitter.
  (async () => {
    for (let i = 0; i < 3 && !stopped; i++) {
      await writeSpeaker(new Uint8Array(bytesPerFrame));
    }
    let next = performance.now();
    while (!stopped) {
      const wait = next - performance.now();
      if (wait > 1) await sleepMs(wait);
      next += frameMs;
      // After a long stall (suspend, GC), resync instead of bursting.
      if (performance.now() - next > 200) next = performance.now();
      let pcm = playout.take(frameSamples);
      if (callAudioCtl.deafened) pcm = new Int16Array(frameSamples);
      const gained = applyPcmGain(pcm, callAudioCtl.spkGain);
      await writeSpeaker(
        new Uint8Array(gained.buffer, gained.byteOffset, gained.byteLength),
      );
      logAudioStats();
    }
  })();

  (async () => {
    try {
      for await (const payload of transport.receive()) {
        if (stopped) break;
        try {
          const raw = payload instanceof Uint8Array
            ? payload
            : new Uint8Array(payload as ArrayBuffer);
          const kind = classifyCallPayload(
            raw.length,
            lastMediaRecv.payloadType,
          );
          if (kind !== "audio") {
            stats.nonAudio++;
            continue;
          }
          const decoded = tryDecodeOpus(raw);
          logAudioShape(raw, decoded);
          const frame = decoded?.frame;
          if (!frame) {
            stats.decodeFail++;
            continue;
          }
          const n = frame.samples.length;
          if (n < SAMPLE_RATE / 400 || n > maxFrameSamples) {
            stats.badSize++;
            continue;
          }
          stats.audio++;
          stats.sizes.set(n, (stats.sizes.get(n) ?? 0) + 1);
          playout.push(new Int16Array(frame.samples));
        } catch (e) {
          if (!stopped) console.error("[call speaker frame]", e);
        }
      }
      if (!stopped) {
        console.error("[call speaker] receive stream ended");
        emitEvent("call_state", {
          callId: activeCall?.id ?? "",
          peer: activeCall?.peer ?? "",
          state: "ended",
        });
        queueMicrotask(() => {
          void endActiveCall({ silent: true });
        });
      }
    } catch (e) {
      if (!stopped) console.error("[call speaker]", e);
    } finally {
      try {
        decoder.close?.();
      } catch { /* ignore */ }
    }
  })();

  return () => {
    stopped = true;
    clearInterval(keepalive);
    try {
      mic.kill("SIGTERM");
    } catch { /* ignore */ }
    try {
      speaker.kill("SIGTERM");
    } catch { /* ignore */ }
    try {
      micReader.cancel();
    } catch { /* ignore */ }
    try {
      spkWriter.close();
    } catch { /* ignore */ }
  };
}

async function endActiveCall(opts: { silent?: boolean } = {}) {
  const cur = activeCall;
  if (!cur || cur.aborted) {
    callLog("endActiveCall skip", {
      hasCall: !!activeCall,
      aborted: activeCall?.aborted,
      silent: !!opts.silent,
    });
    return;
  }
  callLog("endActiveCall", {
    id: cur.id,
    peer: cur.peer,
    hasTransport: !!cur.transport,
    hasRoute: !!cur.route,
    silent: !!opts.silent,
  });
  // Keep the object alive so doCallStart sees aborted=true and skips invite.
  cur.aborted = true;
  resetCallAudioCtl();
  try {
    cur.stopAudio?.();
  } catch { /* ignore */ }

  if (cur.transport) {
    try {
      callLog("hangup — closing transport (REL if SETUP was sent)");
      await cur.transport.close();
      callLog("transport closed");
    } catch (e) {
      callLog("hangup close failed", {
        err: e instanceof Error ? e.message : String(e),
      });
    }
  } else if (cur.route && cur.localMid) {
    callLog("hangup before invite — no PLANET SETUP to cancel");
  }

  if (activeCall === cur) activeCall = null;

  if (!opts.silent) {
    emitEvent("call_state", {
      callId: cur.id,
      peer: cur.peer,
      state: "ended",
    });
  }
}

export async function doCallEnd(id: number | string | null) {
  const offer = incomingOffer;
  incomingOffer = null;
  clearOfferTimer(offer);
  abortUnverifiedWatch(offer);
  await endActiveCall();
  ok(id, { ended: true });
}

export function resetIncomingCall() {
  const offer = incomingOffer;
  incomingOffer = null;
  clearOfferTimer(offer);
  abortUnverifiedWatch(offer);
}

export type IncomingCallInput = {
  audio?: IncomingAudioCall | { callId?: unknown; callerMid?: unknown };
  callMid?: unknown;
  from?: unknown;
  kind?: unknown;
  raw?: { param1?: unknown; param2?: unknown; param3?: unknown };
};

export type CancelCallInput = {
  callMid?: unknown;
  from?: unknown;
  reason?: unknown;
  raw?: { param1?: unknown; param2?: unknown; param3?: unknown };
};

const LINE_MID_RE = /^[ucr][0-9a-f]{32}$/;
const SAFE_CALL_KIND_RE = /^[A-Za-z0-9_-]{1,32}$/;

function isLineMid(value: unknown): value is string {
  return typeof value === "string" && LINE_MID_RE.test(value);
}

function parseCallJson(value: unknown): Record<string, unknown> | null {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  if (!trimmed.startsWith("{") || trimmed.length > 32768) return null;
  try {
    const parsed = JSON.parse(trimmed);
    return parsed && typeof parsed === "object" && !Array.isArray(parsed)
      ? parsed as Record<string, unknown>
      : null;
  } catch {
    return null;
  }
}

function resolveCallKind(
  rawKind: unknown,
  meta: Record<string, unknown> | null,
): string {
  if (meta) {
    const code = String(meta.k ?? meta.d ?? "").trim().toUpperCase();
    if (code === "CV" || code === "VIDEO") return "VIDEO";
    if (code === "CA" || code === "AUDIO") return "AUDIO";
    if (typeof meta.g === "string" && meta.g.trim()) return "GROUP";
    return "CALL";
  }
  const text = String(rawKind ?? "").trim();
  if (!text) return "AUDIO";
  if (SAFE_CALL_KIND_RE.test(text)) return text.toUpperCase();
  return "CALL";
}

function sanitizeCallReason(rawReason: unknown): string {
  const text = String(rawReason ?? "").trim();
  if (!text) return "";
  if (text.startsWith("{") || text.length > 128) return "";
  return text;
}

// linejs の parseIncomingCall は音声通話(CA)以外で param1(相手MID)と param2(トークン)を
// 取り違え、param3 の生 JSON を kind へ渡すためここで正規化する。
export function normalizeIncomingCall(ev: IncomingCallInput): {
  callId: string;
  from: string;
  kind: string;
} {
  const raw = ev.raw;
  const meta = parseCallJson(raw?.param3) ?? parseCallJson(ev.kind);

  let from = "";
  if (isLineMid(ev.audio?.callerMid)) {
    from = ev.audio.callerMid;
  } else if (isLineMid(ev.from)) {
    from = ev.from;
  } else if (isLineMid(raw?.param1)) {
    from = raw.param1;
  } else if (isLineMid(ev.callMid)) {
    from = ev.callMid;
  } else if (isLineMid(meta?.g)) {
    from = meta.g;
  } else {
    from = String(ev.from ?? "");
  }

  let callId = "";
  if (typeof ev.audio?.callId === "string" && ev.audio.callId.trim()) {
    callId = ev.audio.callId.trim();
  } else if (typeof meta?.vs === "string" && meta.vs.trim()) {
    callId = meta.vs.trim();
  } else if (typeof meta?.n === "string" && meta.n.trim()) {
    callId = meta.n.trim();
  } else if (typeof raw?.param2 === "string" && raw.param2.trim()) {
    callId = raw.param2.trim();
  } else if (typeof ev.callMid === "string" && ev.callMid !== from) {
    callId = ev.callMid;
  } else if (typeof ev.from === "string" && ev.from !== from) {
    callId = ev.from;
  }

  const kind = ev.audio ? "AUDIO" : resolveCallKind(ev.kind, meta);
  return { callId, from, kind };
}

export function normalizeCancelCall(ev: CancelCallInput): {
  callId: string;
  from: string;
  reason: string;
} {
  const raw = ev.raw;
  const meta = parseCallJson(raw?.param3) ?? parseCallJson(ev.reason);

  let from = "";
  if (isLineMid(ev.from)) {
    from = ev.from;
  } else if (isLineMid(raw?.param1)) {
    from = raw.param1;
  } else if (isLineMid(ev.callMid)) {
    from = ev.callMid;
  } else if (isLineMid(meta?.g)) {
    from = meta.g;
  } else {
    from = String(ev.from ?? "");
  }

  let callId = "";
  if (typeof meta?.vs === "string" && meta.vs.trim()) {
    callId = meta.vs.trim();
  } else if (typeof ev.callMid === "string" && ev.callMid !== from) {
    callId = ev.callMid;
  } else if (typeof raw?.param2 === "string" && raw.param2.trim()) {
    callId = raw.param2.trim();
  } else if (typeof ev.from === "string" && ev.from !== from) {
    callId = ev.from;
  }

  return {
    callId,
    from,
    reason: sanitizeCallReason(ev.reason),
  };
}

function isFullIncomingAudio(
  audio: IncomingCallInput["audio"],
): audio is IncomingAudioCall {
  if (!audio || typeof audio !== "object") return false;
  const candidate = audio as Partial<IncomingAudioCall>;
  return typeof candidate.callId === "string" &&
    typeof candidate.callerMid === "string" &&
    typeof candidate.localMid === "string" &&
    candidate.credential instanceof Uint8Array &&
    !!candidate.route && typeof candidate.route === "object";
}

function extractIncomingToken(ev: IncomingCallInput): string {
  const meta = parseCallJson(ev.raw?.param3) ?? parseCallJson(ev.kind);
  if (typeof meta?.n === "string" && meta.n.trim()) return meta.n.trim();
  if (typeof ev.raw?.param2 === "string" && ev.raw.param2.trim()) {
    return ev.raw.param2.trim();
  }
  const fromText = typeof ev.from === "string" ? ev.from.trim() : "";
  if (fromText && !LINE_MID_RE.test(fromText)) return fromText;
  return "";
}

function matchesIncomingOffer(
  offer: IncomingOffer,
  from: string,
  callId: string,
): boolean {
  if (from && offer.from === from) return true;
  if (callId && (offer.callId === callId || offer.token === callId)) {
    return true;
  }
  return !from && !callId;
}

export function handleIncomingCall(ev: IncomingCallInput) {
  const { callId, from, kind } = normalizeIncomingCall(ev);
  const prev = incomingOffer;
  clearOfferTimer(prev);
  abortUnverifiedWatch(prev);

  const audio = isFullIncomingAudio(ev.audio) ? ev.audio : undefined;
  const offer: IncomingOffer = {
    callId,
    token: extractIncomingToken(ev),
    from,
    kind,
    audio,
    generation: ++incomingGeneration,
    verified: false,
  };
  const timeoutMs = runtime.incomingTimeoutMs ?? DEFAULT_INCOMING_TIMEOUT_MS;
  if (timeoutMs > 0) {
    offer.timer = setTimeout(() => {
      dismissIncomingOffer(offer, "timeout");
    }, timeoutMs);
  }
  incomingOffer = offer;
  emitEvent("call_incoming", { callId, from, kind });

  if (audio) {
    startIncomingAudioWatch(offer, audio);
  }
}

export function handleCallMessage(chatMid: string) {
  const offer = incomingOffer;
  if (!offer || !chatMid || offer.from !== chatMid) return;
  dismissIncomingOffer(offer, "handled_elsewhere");
}

export function handleCallCancel(ev: CancelCallInput) {
  const { callId, from, reason } = normalizeCancelCall(ev);
  const offer = incomingOffer;
  const matchedOffer = offer && matchesIncomingOffer(offer, from, callId)
    ? offer
    : null;
  const matchedActive = activeCall &&
    ((from && activeCall.peer === from) ||
      (callId && activeCall.id === callId) || !from);

  if (matchedOffer) {
    incomingOffer = null;
    clearOfferTimer(matchedOffer);
    abortUnverifiedWatch(matchedOffer);
  }
  if (matchedOffer || matchedActive) {
    emitEvent("call_canceled", {
      callId: callId || matchedOffer?.callId || "",
      from: from || matchedOffer?.from || "",
      reason,
    });
  }
  if (matchedActive) {
    void endActiveCall();
  }
}

export function updateCallAudio(params: Json) {
  if (params.muted !== undefined) callAudioCtl.muted = !!params.muted;
  if (params.deafened !== undefined) callAudioCtl.deafened = !!params.deafened;
  if (params.micGain !== undefined) {
    callAudioCtl.micGain = clampGain(params.micGain, callAudioCtl.micGain);
  }
  if (params.spkGain !== undefined) {
    callAudioCtl.spkGain = clampGain(params.spkGain, callAudioCtl.spkGain);
  }
  return { ...callAudioCtl };
}
