/**
 * Voice capture for the Tauri webview.
 *
 * Owns a `getUserMedia` `MediaStream`, an `AudioContext`, an `AnalyserNode`
 * (so the UI can paint a waveform), and a `ScriptProcessorNode` that drains
 * captured audio into a Float32 buffer. On `stop()` the captured PCM is
 * resampled to 16 kHz mono via an `OfflineAudioContext` — Whisper insists on
 * that rate.
 *
 * `ScriptProcessorNode` is deprecated but still ships in every webview we
 * target and avoids the AudioWorklet module-loading dance. Recordings here
 * are short (single-digit seconds for the spike), so the main-thread cost is
 * negligible.
 */

/** Sample rate Whisper expects. The Rust side checks for this. */
export const VOICE_SAMPLE_RATE = 16_000;

/** Live signal for the UI to drive a waveform canvas. */
export interface VoiceCaptureAnalyser {
  readonly node: AnalyserNode;
  readonly buffer: Uint8Array;
}

export interface VoiceCaptureHandle {
  /** AnalyserNode + a pre-allocated byte buffer to paint into. */
  analyser: VoiceCaptureAnalyser;
  /** Stop, resample to 16 kHz mono, and resolve with the PCM. */
  stop: () => Promise<Float32Array>;
  /** Tear down without producing a result (mic indicator goes away). */
  cancel: () => void;
}

/**
 * Begin recording. Resolves once the mic stream is live (UI can start
 * drawing the waveform). Rejects if the user denies permission or no
 * microphone is available.
 */
export async function startVoiceCapture(): Promise<VoiceCaptureHandle> {
  const stream = await navigator.mediaDevices.getUserMedia({
    audio: {
      channelCount: 1,
      echoCancellation: true,
      noiseSuppression: true,
      autoGainControl: true,
    },
  });

  // The browser will usually hand back 44.1 or 48 kHz regardless of what we
  // request. Capture at whatever it gives us; we'll resample on stop().
  const AudioCtor: typeof AudioContext =
    window.AudioContext ?? (window as unknown as { webkitAudioContext: typeof AudioContext }).webkitAudioContext;
  const ctx = new AudioCtor();
  const source = ctx.createMediaStreamSource(stream);

  const analyserNode = ctx.createAnalyser();
  analyserNode.fftSize = 1024;
  analyserNode.smoothingTimeConstant = 0.5;
  const analyserBuffer = new Uint8Array(analyserNode.frequencyBinCount);
  source.connect(analyserNode);

  // ScriptProcessorNode: deprecated but universally supported. Buffer size
  // 4096 keeps onaudioprocess at ~10 Hz on 44.1 kHz hardware, which is well
  // below typing-jitter territory.
  const processor = ctx.createScriptProcessor(4096, 1, 1);
  const chunks: Float32Array[] = [];
  let totalSamples = 0;
  processor.onaudioprocess = (event: AudioProcessingEvent) => {
    const channel = event.inputBuffer.getChannelData(0);
    // getChannelData returns a view into the AudioBuffer's internal storage,
    // which gets reused on the next event — we have to copy.
    const copy = new Float32Array(channel.length);
    copy.set(channel);
    chunks.push(copy);
    totalSamples += copy.length;
  };
  source.connect(processor);
  // The processor's onaudioprocess only fires when it has somewhere to send
  // its output. Route to destination with a zero-gain so audio data flows
  // without feeding back to the speakers.
  const muteGain = ctx.createGain();
  muteGain.gain.value = 0;
  processor.connect(muteGain);
  muteGain.connect(ctx.destination);

  let torn = false;
  const teardown = (): void => {
    if (torn) return;
    torn = true;
    try {
      processor.disconnect();
    } catch {
      /* node may already be disconnected */
    }
    try {
      source.disconnect();
    } catch {
      /* same */
    }
    try {
      analyserNode.disconnect();
    } catch {
      /* same */
    }
    for (const track of stream.getTracks()) track.stop();
    void ctx.close();
  };

  return {
    analyser: { node: analyserNode, buffer: analyserBuffer },
    async stop(): Promise<Float32Array> {
      const sourceRate = ctx.sampleRate;
      teardown();
      if (totalSamples === 0) {
        return new Float32Array(0);
      }
      // Concatenate raw chunks into a single buffer at the source rate.
      const flat = new Float32Array(totalSamples);
      let offset = 0;
      for (const c of chunks) {
        flat.set(c, offset);
        offset += c.length;
      }
      if (Math.abs(sourceRate - VOICE_SAMPLE_RATE) < 1) {
        return flat;
      }
      return resampleTo16kMono(flat, sourceRate);
    },
    cancel(): void {
      teardown();
      chunks.length = 0;
    },
  };
}

/**
 * Resample a single-channel Float32 buffer to 16 kHz using the browser's
 * built-in resampler (OfflineAudioContext renders the buffer at the target
 * rate). This is higher quality than a hand-rolled linear interpolator and
 * avoids us shipping a sinc kernel.
 */
async function resampleTo16kMono(pcm: Float32Array, sourceRate: number): Promise<Float32Array> {
  const sourceCtx: typeof AudioContext =
    window.AudioContext ?? (window as unknown as { webkitAudioContext: typeof AudioContext }).webkitAudioContext;
  // We need an AudioBuffer at the source rate to feed the OfflineAudioContext.
  // Create a throwaway online context just to call createBuffer() — its
  // sampleRate is unused (we set the buffer's rate explicitly).
  const tmp = new sourceCtx();
  const inputBuffer = tmp.createBuffer(1, pcm.length, sourceRate);
  // `copyToChannel` only accepts a Float32Array backed by a (non-shared)
  // ArrayBuffer, which TS's typing of MediaStream-derived Float32Arrays
  // doesn't statically guarantee. `getChannelData().set()` sidesteps that.
  inputBuffer.getChannelData(0).set(pcm);
  void tmp.close();

  const targetLength = Math.ceil((pcm.length * VOICE_SAMPLE_RATE) / sourceRate);
  // Some webviews (older WebKit) require sampleRate in the [8000, 96000]
  // range, so 16000 is safe everywhere.
  const offline = new OfflineAudioContext(1, targetLength, VOICE_SAMPLE_RATE);
  const node = offline.createBufferSource();
  node.buffer = inputBuffer;
  node.connect(offline.destination);
  node.start(0);
  const rendered = await offline.startRendering();
  return rendered.getChannelData(0).slice();
}

/**
 * Convert a Float32Array of PCM samples to a Uint8Array view over the same
 * underlying bytes — used to hand the audio to a Tauri command without an
 * extra copy.
 */
export function pcmToBytes(pcm: Float32Array): Uint8Array {
  return new Uint8Array(pcm.buffer, pcm.byteOffset, pcm.byteLength);
}
