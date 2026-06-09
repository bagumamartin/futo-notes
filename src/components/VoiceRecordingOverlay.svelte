<script lang="ts">
  /**
   * Full-screen voice recording UI. Mounts when the user slides off the FAB
   * onto the mic popover. Owns the mic stream, paints a live waveform, and
   * hands the PCM off to the `voice_transcribe` Tauri command on stop.
   *
   * Emits `oncomplete(text)` with the transcription, or `oncancel()` when
   * the user backs out.
   */

  import { onMount, onDestroy } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import { listen, type UnlistenFn } from '@tauri-apps/api/event';
  import { portal } from '$lib/util/portal';
  import { startVoiceCapture, pcmToBytes, VOICE_SAMPLE_RATE, type VoiceCaptureHandle } from '$lib/voiceCapture';

  interface Props {
    oncomplete: (text: string) => void;
    oncancel: () => void;
  }

  const { oncomplete, oncancel }: Props = $props();

  // `downloading` + `loading` cover the pre-record setup so the user sees
  // exactly what's happening instead of staring at "Transcribing…" while
  // bytes fly. Order in the happy path: starting → (downloading? → loading?)
  // → listening → transcribing → done. On a warm cache: starting → listening.
  type Phase =
    | 'starting'      // ensure_model in flight, mic not yet open
    | 'downloading'   // model file being fetched, progress bar
    | 'loading'       // model loaded + Metal kernels JIT-compiling
    | 'listening'     // mic live, waveform visible
    | 'transcribing'  // user stopped, whisper running
    | 'done'          // success — brief checkmark before dismissing
    | 'error';
  let phase = $state<Phase>('starting');
  let errorMessage = $state('');

  interface DownloadProgress {
    bytesDownloaded: number;
    totalBytes: number | null;
  }
  let downloadProgress = $state<DownloadProgress | null>(null);

  let handle: VoiceCaptureHandle | null = null;
  let canvas: HTMLCanvasElement | null = $state(null);
  let frameId: number | null = null;
  let canceled = false;
  let unlistenStatus: UnlistenFn | null = null;
  let unlistenProgress: UnlistenFn | null = null;

  onMount(() => {
    void begin();
  });

  onDestroy(() => {
    if (frameId !== null) cancelAnimationFrame(frameId);
    handle?.cancel();
    unlistenStatus?.();
    unlistenProgress?.();
  });

  async function begin(): Promise<void> {
    try {
      // Wire status + progress listeners BEFORE invoking ensure_model so we
      // don't miss the first events.
      unlistenStatus = await listen<string>('voice-status', (event) => {
        if (canceled) return;
        if (event.payload === 'downloading_model') {
          phase = 'downloading';
        } else if (event.payload === 'loading_model') {
          // Stay on `downloading` if we never moved off `starting` — a fully
          // cached + warm model emits `loading_model` instantly and we'd
          // rather not flash a "Loading model…" state for ~10 ms.
          if (phase === 'downloading') phase = 'loading';
        }
      });
      unlistenProgress = await listen<DownloadProgress>(
        'voice-download-progress',
        (event) => {
          if (canceled) return;
          downloadProgress = event.payload;
        },
      );

      // Block until the model is downloaded, loaded, and Metal-warmed. On a
      // warm cache this returns in well under a frame; on first run it
      // downloads ~32 MB and JIT-compiles Metal kernels.
      await invoke('voice_ensure_model');
      if (canceled) return;

      // Tear the listeners down now — handleStop attaches its own for the
      // transcribe phase if needed.
      unlistenStatus?.();
      unlistenStatus = null;
      unlistenProgress?.();
      unlistenProgress = null;

      phase = 'starting';
      handle = await startVoiceCapture();
      if (canceled) {
        handle.cancel();
        return;
      }
      phase = 'listening';
      drawLoop();
    } catch (err) {
      errorMessage = (err as Error)?.message ?? 'Microphone unavailable';
      phase = 'error';
    }
  }

  function drawLoop(): void {
    if (canceled || !handle || !canvas) return;
    const { node, buffer } = handle.analyser;
    node.getByteTimeDomainData(buffer);
    paintWaveform(canvas, buffer);
    frameId = requestAnimationFrame(drawLoop);
  }

  async function handleStop(): Promise<void> {
    if (!handle || phase !== 'listening') return;
    phase = 'transcribing';
    if (frameId !== null) {
      cancelAnimationFrame(frameId);
      frameId = null;
    }
    try {
      const pcm = await handle.stop();
      handle = null;
      if (pcm.length === 0) {
        phase = 'done';
        await wait(250);
        oncomplete('');
        return;
      }
      // Wire the listener BEFORE invoke fires so we don't miss the
      // downloading_model emit when the backend has to fetch the model
      // on first run.
      unlistenStatus = await listen<string>('voice-status', (event) => {
        if (event.payload === 'downloading_model') {
          phase = 'downloading';
        } else if (event.payload === 'transcribing') {
          phase = 'transcribing';
        }
      });
      const result = await invoke<TranscribeResult>('voice_transcribe', {
        audio: pcmToBytes(pcm),
        sampleRate: VOICE_SAMPLE_RATE,
      });
      unlistenStatus?.();
      unlistenStatus = null;
      phase = 'done';
      await wait(250);
      oncomplete(result.text ?? '');
    } catch (err) {
      errorMessage = (err as Error)?.message ?? String(err);
      phase = 'error';
      unlistenStatus?.();
      unlistenStatus = null;
    }
  }

  function wait(ms: number): Promise<void> {
    return new Promise((resolve) => setTimeout(resolve, ms));
  }

  function formatMb(bytes: number): string {
    const mb = bytes / (1024 * 1024);
    return mb < 10 ? mb.toFixed(1) : Math.round(mb).toString();
  }

  function handleCancel(): void {
    canceled = true;
    if (frameId !== null) {
      cancelAnimationFrame(frameId);
      frameId = null;
    }
    handle?.cancel();
    handle = null;
    oncancel();
  }

  interface TranscribeResult {
    text: string;
    transcribeMs: number;
    modelPath: string;
  }

  function paintWaveform(target: HTMLCanvasElement, samples: Uint8Array): void {
    const ctx = target.getContext('2d');
    if (!ctx) return;
    // Match the backing-store size to CSS pixels × devicePixelRatio so the
    // line stays crisp on retina/HiDPI displays.
    const dpr = window.devicePixelRatio || 1;
    const cssW = target.clientWidth || target.width;
    const cssH = target.clientHeight || target.height;
    const wantW = Math.round(cssW * dpr);
    const wantH = Math.round(cssH * dpr);
    if (target.width !== wantW || target.height !== wantH) {
      target.width = wantW;
      target.height = wantH;
    }
    ctx.clearRect(0, 0, target.width, target.height);
    ctx.lineWidth = 2 * dpr;
    ctx.strokeStyle = 'rgba(255, 255, 255, 0.95)';
    ctx.beginPath();
    const sliceW = target.width / samples.length;
    let x = 0;
    for (let i = 0; i < samples.length; i++) {
      const v = samples[i] / 128.0; // [0, 2]
      const y = (v * target.height) / 2;
      if (i === 0) ctx.moveTo(x, y);
      else ctx.lineTo(x, y);
      x += sliceW;
    }
    ctx.lineTo(target.width, target.height / 2);
    ctx.stroke();
  }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events a11y_no_static_element_interactions -->
<div use:portal class="voice-overlay" role="dialog" aria-modal="true">
  <button
    type="button"
    class="voice-cancel"
    aria-label="Cancel recording"
    onclick={handleCancel}
    disabled={phase === 'transcribing' || phase === 'done'}
  >
    <svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.25" stroke-linecap="round" stroke-linejoin="round">
      <line x1="18" y1="6" x2="6" y2="18"/>
      <line x1="6" y1="6" x2="18" y2="18"/>
    </svg>
  </button>

  <div class="voice-stage">
    <div class="voice-status" aria-live="polite">
      {#if phase === 'starting'}Preparing…{/if}
      {#if phase === 'downloading'}Downloading model…{/if}
      {#if phase === 'loading'}Loading model…{/if}
      {#if phase === 'listening'}Listening…{/if}
      {#if phase === 'transcribing'}Transcribing…{/if}
      {#if phase === 'done'}Done{/if}
      {#if phase === 'error'}Mic error{/if}
    </div>
    {#if phase === 'error'}
      <div class="voice-error">{errorMessage}</div>
    {:else if phase === 'done'}
      <div class="voice-done">
        <svg width="64" height="64" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M5 12l5 5L20 7"/>
        </svg>
      </div>
    {:else if phase === 'downloading'}
      <div class="voice-download">
        <div
          class="voice-progress-track"
          role="progressbar"
          aria-valuemin="0"
          aria-valuemax={downloadProgress?.totalBytes ?? undefined}
          aria-valuenow={downloadProgress?.bytesDownloaded ?? undefined}
        >
          {#if downloadProgress && downloadProgress.totalBytes}
            <div
              class="voice-progress-fill"
              style="width: {Math.min(100, (downloadProgress.bytesDownloaded / downloadProgress.totalBytes) * 100)}%"
            ></div>
          {:else}
            <div class="voice-progress-indeterminate"></div>
          {/if}
        </div>
        <div class="voice-progress-text">
          {#if downloadProgress && downloadProgress.totalBytes}
            {formatMb(downloadProgress.bytesDownloaded)} / {formatMb(downloadProgress.totalBytes)} MB
          {:else if downloadProgress}
            {formatMb(downloadProgress.bytesDownloaded)} MB
          {:else}
            Starting download…
          {/if}
        </div>
        <div class="voice-subtle">First time only</div>
      </div>
    {:else if phase === 'loading'}
      <div class="voice-spinner" aria-hidden="true"></div>
    {:else}
      <canvas
        bind:this={canvas}
        class="voice-waveform"
        width="640"
        height="160"
        class:dim={phase !== 'listening'}
      ></canvas>
    {/if}
  </div>

  <div class="voice-stop-row">
    {#if phase === 'error'}
      <button type="button" class="voice-stop voice-stop-error" onclick={handleCancel}>
        Close
      </button>
    {:else if phase !== 'listening'}
      <!-- No stop button outside the active recording window. Reserve the
           slot so the layout doesn't jump when the button reappears. -->
      <div class="voice-stop-spacer" aria-hidden="true"></div>
    {:else}
      <button
        type="button"
        class="voice-stop"
        aria-label="Stop recording"
        onclick={handleStop}
      >
        <span class="stop-icon" aria-hidden="true"></span>
      </button>
    {/if}
  </div>
</div>

<style>
  .voice-overlay {
    position: fixed;
    inset: 0;
    z-index: 1000;
    background: rgba(8, 10, 14, 0.95);
    backdrop-filter: blur(8px);
    -webkit-backdrop-filter: blur(8px);
    color: #fff;
    display: flex;
    flex-direction: column;
    align-items: stretch;
    justify-content: space-between;
    padding: max(20px, env(safe-area-inset-top, 0)) 20px
      max(28px, env(safe-area-inset-bottom, 0));
    overscroll-behavior: contain;
  }

  .voice-cancel {
    align-self: flex-start;
    background: transparent;
    border: none;
    color: rgba(255, 255, 255, 0.85);
    padding: 8px;
    cursor: pointer;
    border-radius: 999px;
  }
  .voice-cancel:disabled {
    opacity: 0.35;
    cursor: default;
  }

  .voice-stage {
    flex: 1 1 auto;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 18px;
  }

  .voice-status {
    font-size: 1.05rem;
    color: rgba(255, 255, 255, 0.78);
    letter-spacing: 0.01em;
  }

  .voice-waveform {
    width: min(640px, 92vw);
    height: 160px;
    opacity: 1;
    transition: opacity 200ms ease;
  }
  .voice-waveform.dim {
    opacity: 0.35;
  }

  .voice-error {
    font-size: 0.95rem;
    color: rgba(255, 180, 180, 0.95);
    max-width: 32ch;
    text-align: center;
  }

  .voice-subtle {
    font-size: 0.85rem;
    color: rgba(255, 255, 255, 0.55);
    margin-top: -4px;
  }

  .voice-download {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 10px;
    width: min(360px, 80vw);
  }

  .voice-progress-track {
    width: 100%;
    height: 8px;
    background: rgba(255, 255, 255, 0.12);
    border-radius: 999px;
    overflow: hidden;
    position: relative;
  }

  .voice-progress-fill {
    height: 100%;
    background: #60a5fa;
    border-radius: 999px;
    transition: width 120ms linear;
  }

  /* Used when the server didn't return a Content-Length. Slides a band
     across the track so the user knows the download is alive. */
  .voice-progress-indeterminate {
    position: absolute;
    inset: 0;
    background: linear-gradient(
      90deg,
      transparent 0%,
      rgba(96, 165, 250, 0.7) 50%,
      transparent 100%
    );
    width: 40%;
    animation: voice-progress-slide 1.4s ease-in-out infinite;
  }

  @keyframes voice-progress-slide {
    0%   { transform: translateX(-100%); }
    100% { transform: translateX(250%); }
  }

  .voice-progress-text {
    font-variant-numeric: tabular-nums;
    font-size: 0.95rem;
    color: rgba(255, 255, 255, 0.88);
  }

  .voice-spinner {
    width: 36px;
    height: 36px;
    border-radius: 50%;
    border: 3px solid rgba(255, 255, 255, 0.18);
    border-top-color: rgba(255, 255, 255, 0.85);
    animation: voice-spinner-rot 720ms linear infinite;
  }

  @keyframes voice-spinner-rot {
    to { transform: rotate(360deg); }
  }

  .voice-done {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 96px;
    height: 96px;
    border-radius: 999px;
    background: rgba(16, 185, 129, 0.18);
    color: #34d399;
    animation: voice-done-pop 180ms ease-out;
  }
  @keyframes voice-done-pop {
    from { transform: scale(0.72); opacity: 0; }
    to   { transform: scale(1);    opacity: 1; }
  }

  .voice-stop-row {
    display: flex;
    justify-content: center;
    align-items: center;
  }
  .voice-stop-spacer {
    width: 84px;
    height: 84px;
  }

  .voice-stop {
    width: 84px;
    height: 84px;
    border-radius: 999px;
    background: #ef4444;
    border: none;
    color: #fff;
    cursor: pointer;
    box-shadow: 0 6px 24px rgba(239, 68, 68, 0.4);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    transition: transform 100ms ease;
  }
  .voice-stop:active:not(:disabled) {
    transform: scale(0.95);
  }
  .voice-stop:disabled {
    opacity: 0.45;
    cursor: default;
    box-shadow: none;
  }
  .stop-icon {
    display: block;
    width: 28px;
    height: 28px;
    background: #fff;
    border-radius: 4px;
  }
  .voice-stop-error {
    width: auto;
    height: auto;
    padding: 12px 22px;
    border-radius: 10px;
    background: rgba(255, 255, 255, 0.12);
    box-shadow: none;
  }
</style>
