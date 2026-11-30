import { assertEquals } from "@std/assert";
import type { IncomingAudioCall, PlanetEndReason } from "@evex/linejs/call";
import {
  CallPlayoutBuffer,
  classifyCallPayload,
  configureCallRuntime,
  decodePlanetAudio,
  describeOpusToc,
  handleCallCancel,
  handleCallMessage,
  handleIncomingCall,
  normalizeCancelCall,
  normalizeIncomingCall,
  resetIncomingCall,
  summarizeCallAudioStats,
} from "../src/calls.ts";

const PEER_MID = "ubdd716f5b629aebc43caa2edd7505591";
const OTHER_MID = "u9f049104dd93745b7d0ff9e4fd896e65";
const SELF_MID = "u4e1ca228e9959a69bc018417ffc391d6";
const GROUP_MID = "c4cb2ea1bc2ca922853d2bde760f6d16b";

function sampleAudio(callId = "CALL-AUDIO-1"): IncomingAudioCall {
  return {
    callId,
    callerMid: PEER_MID,
    localMid: SELF_MID,
    createdAt: 1795736950181,
    credential: new Uint8Array(32),
    route: {
      voipAddress: "127.0.0.1",
      voipAddress6: "",
      voipUdpPort: 10000,
      commParam: "{}",
      fromToken: "TOK12345",
      fromZone: "jpdc",
      toZone: "jpdc",
      toMid: PEER_MID,
    },
  };
}

Deno.test("1対1音声通話の着信イベントはそのまま正規化される", () => {
  const result = normalizeIncomingCall({
    audio: {
      callId: "179557B9-DB30-4ED4-BA9E-C052C8005894",
      callerMid: PEER_MID,
    },
    callMid: "179557B9-DB30-4ED4-BA9E-C052C8005894",
    from: PEER_MID,
    kind: "AUDIO",
  });
  assertEquals(result, {
    callId: "179557B9-DB30-4ED4-BA9E-C052C8005894",
    from: PEER_MID,
    kind: "AUDIO",
  });
});

Deno.test("ビデオ通話着信でparam1/param2がずれても発信者MID・通話ID・種別を復元し鍵JSONを漏らさない", () => {
  const rawJson = JSON.stringify({
    d: "CV",
    k: "CV",
    n: "2WHVV9V27Z",
    vs: "68A4A1BB-13DC-4361-900C-1F7381C104A4",
    vc: JSON.stringify({ mpkey: "fixture-secret-key" }),
  });
  const result = normalizeIncomingCall({
    callMid: PEER_MID,
    from: "2WHVV9V27Z",
    kind: rawJson,
    raw: {
      param1: PEER_MID,
      param2: "2WHVV9V27Z",
      param3: rawJson,
    },
  });
  assertEquals(result, {
    callId: "68A4A1BB-13DC-4361-900C-1F7381C104A4",
    from: PEER_MID,
    kind: "VIDEO",
  });
});

Deno.test("グループ通話や未知のJSONペイロードでも発信者MIDを抽出し生JSONをkindにしない", () => {
  const groupJson = JSON.stringify({
    g: GROUP_MID,
    n: "TOKEN12345",
    vs: "AAA-BBB",
  });
  assertEquals(
    normalizeIncomingCall({
      callMid: "TOKEN12345",
      from: "TOKEN12345",
      kind: groupJson,
    }),
    {
      callId: "AAA-BBB",
      from: GROUP_MID,
      kind: "GROUP",
    },
  );
  assertEquals(
    normalizeIncomingCall({
      callMid: PEER_MID,
      from: "TOKEN12345",
      kind: '{"unknown":true}',
    }),
    {
      callId: "TOKEN12345",
      from: PEER_MID,
      kind: "CALL",
    },
  );
});

Deno.test("通話キャンセルでcallMidとfromが入れ替わっても相手MIDと通話IDを復元する", () => {
  assertEquals(
    normalizeCancelCall({
      callMid: PEER_MID,
      from: "2WHVV9V27Z",
      reason: '{"secret":"drop"}',
      raw: {
        param1: PEER_MID,
        param2: "2WHVV9V27Z",
        param3: '{"secret":"drop"}',
      },
    }),
    {
      callId: "2WHVV9V27Z",
      from: PEER_MID,
      reason: "",
    },
  );
});

Deno.test("handleIncomingCallとhandleCallCancelが正規化済みペイロードを通知する", () => {
  const events: Array<{ event: string; payload: Record<string, unknown> }> = [];
  configureCallRuntime({
    getClient: () => null,
    loadAuthDevice: () => Promise.resolve("ANDROIDSECONDARY"),
    emitEvent: (event, payload = {}) => {
      events.push({ event, payload });
    },
    ok: () => {},
    fail: () => {},
    incomingTimeoutMs: 0,
  });

  const rawJson = JSON.stringify({
    k: "CV",
    n: "2WHVV9V27Z",
    vs: "A3CF92B3-570C-4CD6-B2D7-9C0F5263BBA6",
  });
  handleIncomingCall({
    callMid: PEER_MID,
    from: "2WHVV9V27Z",
    kind: rawJson,
  });
  handleCallCancel({
    callMid: PEER_MID,
    from: "2WHVV9V27Z",
    reason: "CANCELED",
  });
  // 既に終了済みの着信に対する重複キャンセルは再送しない。
  handleCallCancel({
    callMid: PEER_MID,
    from: "2WHVV9V27Z",
    reason: "CANCELED",
  });

  assertEquals(events, [
    {
      event: "call_incoming",
      payload: {
        callId: "A3CF92B3-570C-4CD6-B2D7-9C0F5263BBA6",
        from: PEER_MID,
        kind: "VIDEO",
      },
    },
    {
      event: "call_canceled",
      payload: {
        callId: "2WHVV9V27Z",
        from: PEER_MID,
        reason: "CANCELED",
      },
    },
  ]);
  resetIncomingCall();
});

Deno.test("他端末で応答しPLANETからリモート解放が届いたら即座に着信通知を止める", async () => {
  const events: Array<{ event: string; payload: Record<string, unknown> }> = [];
  let resolveEnded!: (reason: PlanetEndReason) => void;
  let closedAfterRemote = 0;
  let declined = 0;
  configureCallRuntime({
    getClient: () => null,
    loadAuthDevice: () => Promise.resolve("ANDROIDSECONDARY"),
    emitEvent: (event, payload = {}) => {
      events.push({ event, payload });
    },
    ok: () => {},
    fail: () => {},
    incomingTimeoutMs: 0,
    watchIncomingAudio: () =>
      Promise.resolve({
        ended: new Promise<PlanetEndReason>((resolve) => {
          resolveEnded = resolve;
        }),
        accept: () => Promise.resolve({ mediaReady: true }),
        transport: {
          connect: () => Promise.resolve(),
          close: () => Promise.resolve(),
          send: () => Promise.resolve(),
          receive: async function* () {},
        },
        decline: () => {
          declined++;
          return Promise.resolve();
        },
        closeAfterRemote: () => {
          closedAfterRemote++;
          return Promise.resolve();
        },
      }),
  });

  const audio = sampleAudio("UUID-REMOTE-ANSWER");
  handleIncomingCall({
    audio,
    callMid: audio.callId,
    from: PEER_MID,
    kind: "AUDIO",
  });
  await Promise.resolve();
  await Promise.resolve();

  resolveEnded({ by: "remote", relCode: 16, releaser: "system" });
  await new Promise((r) => setTimeout(r, 10));

  assertEquals(closedAfterRemote, 1);
  assertEquals(declined, 0);
  assertEquals(events, [
    {
      event: "call_incoming",
      payload: {
        callId: "UUID-REMOTE-ANSWER",
        from: PEER_MID,
        kind: "AUDIO",
      },
    },
    {
      event: "call_canceled",
      payload: {
        callId: "UUID-REMOTE-ANSWER",
        from: PEER_MID,
        reason: "handled_elsewhere",
      },
    },
  ]);
  resetIncomingCall();
});

Deno.test("VERIFY拒否や通話履歴メッセージ・タイムアウトでも着信を止め、他端末通話を誤切断しない", async () => {
  const events: Array<{ event: string; payload: Record<string, unknown> }> = [];
  configureCallRuntime({
    getClient: () => null,
    loadAuthDevice: () => Promise.resolve("ANDROIDSECONDARY"),
    emitEvent: (event, payload = {}) => {
      events.push({ event, payload });
    },
    ok: () => {},
    fail: () => {},
    incomingTimeoutMs: 0,
    watchIncomingAudio: () =>
      Promise.reject(new Error("incoming VERIFY rejected")),
  });

  const audio = sampleAudio("UUID-ALREADY-ANSWERED");
  handleIncomingCall({
    audio,
    callMid: audio.callId,
    from: PEER_MID,
    kind: "AUDIO",
  });
  await new Promise((r) => setTimeout(r, 10));

  assertEquals(events[1], {
    event: "call_canceled",
    payload: {
      callId: "UUID-ALREADY-ANSWERED",
      from: PEER_MID,
      reason: "handled_elsewhere",
    },
  });

  // ビデオ通話など PLANET 監視なしでも CALL 履歴メッセージで着信が閉じる
  events.length = 0;
  handleIncomingCall({
    callMid: PEER_MID,
    from: "2WHVV9V27Z",
    kind: JSON.stringify({ k: "CV", n: "2WHVV9V27Z", vs: "UUID-VIDEO-1" }),
  });
  handleCallMessage(OTHER_MID);
  assertEquals(events.length, 1);
  handleCallMessage(PEER_MID);
  assertEquals(events[1], {
    event: "call_canceled",
    payload: {
      callId: "UUID-VIDEO-1",
      from: PEER_MID,
      reason: "handled_elsewhere",
    },
  });

  // タイムアウト時は通知だけ止め、検証済みセッションへ REL_REQ (decline) を送らない
  events.length = 0;
  let declined = 0;
  configureCallRuntime({
    getClient: () => null,
    loadAuthDevice: () => Promise.resolve("ANDROIDSECONDARY"),
    emitEvent: (event, payload = {}) => {
      events.push({ event, payload });
    },
    ok: () => {},
    fail: () => {},
    incomingTimeoutMs: 15,
    watchIncomingAudio: () =>
      Promise.resolve({
        ended: new Promise<PlanetEndReason>(() => {}),
        accept: () => Promise.resolve({ mediaReady: true }),
        transport: {
          connect: () => Promise.resolve(),
          close: () => Promise.resolve(),
          send: () => Promise.resolve(),
          receive: async function* () {},
        },
        decline: () => {
          declined++;
          return Promise.resolve();
        },
        closeAfterRemote: () => Promise.resolve(),
      }),
  });
  const timedAudio = sampleAudio("UUID-TIMEOUT");
  handleIncomingCall({
    audio: timedAudio,
    callMid: timedAudio.callId,
    from: PEER_MID,
    kind: "AUDIO",
  });
  await new Promise((r) => setTimeout(r, 40));

  assertEquals(declined, 0);
  assertEquals(events[1], {
    event: "call_canceled",
    payload: {
      callId: "UUID-TIMEOUT",
      from: PEER_MID,
      reason: "timeout",
    },
  });
  resetIncomingCall();
});

Deno.test("call audio skips data-channel packets and keeps audio", () => {
  assertEquals(classifyCallPayload(10, 98), "other");
  assertEquals(classifyCallPayload(48, 98), "other");
  assertEquals(classifyCallPayload(48, 96), "audio");
  // Short Opus packets (DTX) are audio when the payload type says so.
  assertEquals(classifyCallPayload(3, 96), "audio");
  assertEquals(classifyCallPayload(2, 96), "other");
  // Unknown payload type: the old size guess.
  assertEquals(classifyCallPayload(9, undefined), "other");
  assertEquals(classifyCallPayload(170, undefined), "audio");
});

Deno.test("call playout buffer turns 60 ms frames into steady 20 ms ticks", () => {
  const tick = 960;
  const buffer = new CallPlayoutBuffer(tick * 4, tick * 15);
  const frame = (value: number) => new Int16Array(2880).fill(value);
  // Nothing plays until 80 ms are buffered.
  buffer.push(frame(1));
  assertEquals(buffer.take(tick).every((v) => v === 0), true);
  buffer.push(frame(2));
  // 120 ms buffered: six ticks of real audio, in order, across frame edges.
  const ticks = Array.from({ length: 6 }, () => buffer.take(tick));
  assertEquals(ticks.map((t) => t[0]), [1, 1, 1, 2, 2, 2]);
  assertEquals(ticks.every((t) => t.every((v) => v === t[0])), true);
  assertEquals(buffer.underruns, 0);
  // Empty: silence, one underrun, then wait for the prebuffer again.
  assertEquals(buffer.take(tick).every((v) => v === 0), true);
  assertEquals(buffer.underruns, 1);
  buffer.push(frame(3));
  assertEquals(buffer.take(tick).every((v) => v === 0), true);
});

Deno.test("call playout buffer drops the oldest audio past its limit", () => {
  const buffer = new CallPlayoutBuffer(960, 960 * 5);
  for (let i = 1; i <= 4; i++) buffer.push(new Int16Array(2880).fill(i));
  assertEquals(buffer.overflows, 3);
  assertEquals(buffer.buffered, 2880);
  assertEquals(buffer.take(960)[0], 4);
});

Deno.test("call audio stats report frame sizes in milliseconds", () => {
  const summary = summarizeCallAudioStats({
    audio: 3,
    nonAudio: 1,
    decodeFail: 0,
    badSize: 0,
    sizes: new Map([[2880, 2], [960, 1]]),
  }, 48_000);
  assertEquals(summary.frames, { "20ms": 1, "60ms": 2 });
  assertEquals(summary.nonAudio, 1);
});

Deno.test("Opus TOC bytes describe mode, frame length and packing", () => {
  assertEquals(describeOpusToc(0x18), "silk/60ms/c0");
  assertEquals(describeOpusToc(0x1b), "silk/60ms/c3");
  assertEquals(describeOpusToc(0x78), "hybrid/20ms/c0");
  assertEquals(describeOpusToc(0xfc), "celt/20ms/c0/st");
  assertEquals(describeOpusToc(0x00), "silk/10ms/c0");
});

Deno.test("PLANET audio skips the varying header byte before Opus", () => {
  // Fake decoder: accepts only packets that start with a real TOC (0x7b/0x6b).
  const decode = (packet: Uint8Array) => {
    if (packet[0] !== 0x7b && packet[0] !== 0x6b) throw new Error("invalid");
    return { samples: new Int16Array(1920) };
  };
  for (const header of [0x10, 0x18, 0x20, 0x40, 0x00]) {
    const raw = new Uint8Array([header, 0x7b, 0x82, 0x4e, 0x80]);
    assertEquals(decodePlanetAudio(raw, decode)?.offset, 1);
  }
  // Bandwidth switch: two header bytes.
  const doubled = new Uint8Array([0x10, 0x7a, 0x6b, 0x82, 0x29]);
  assertEquals(decodePlanetAudio(doubled, decode)?.offset, 2);
  // Offset 0 is never tried, even when it would "decode".
  const anything = () => ({ samples: new Int16Array(480) });
  assertEquals(
    decodePlanetAudio(new Uint8Array([0x7b, 0x82]), anything)?.offset,
    1,
  );
  assertEquals(decodePlanetAudio(new Uint8Array([0x10, 0x00]), decode), null);
});
