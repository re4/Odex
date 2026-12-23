// The microphone worklet delivers 50 ms of mono PCM per block.
const SECOND = 20
const LIMIT = 60 * SECOND
const PAUSE = 17
const START_FINAL = 7
const LEAD = 6

type Events = {
  ready(): void
  device(value: 'cpu' | 'vulkan'): void
  meter(block: Int16Array, seconds: number): void
  caption(text: string): void
  finalizing(value: boolean): void
  result(text: string): Promise<void>
  error(message: string): void
}

type Phrase = {
  blocks: Int16Array[]
  voiced: number
  quiet: number
  previewAt: number
  id: string
  sent: number
  candidate?: Promise<string | undefined>
}

function phrase(): Phrase {
  return { blocks: [], voiced: 0, quiet: 0, previewAt: 0, id: crypto.randomUUID(), sent: 0 }
}

function encode(blocks: Int16Array[]) {
  const pcm = new Int16Array(blocks.length * 800)
  for (let i = 0; i < blocks.length; i++) pcm.set(blocks[i], i * 800)
  const bytes = new Uint8Array(pcm.buffer)
  let binary = ''
  for (let i = 0; i < bytes.length; i += 8192) binary += String.fromCharCode(...bytes.subarray(i, i + 8192))
  return btoa(binary)
}

/** One explicit mic session. A live session spans multiple utterances, including
 * corrections during a turn. Disposing it invalidates every pending result. */
export class SpeechSession {
  private stream?: MediaStream
  private context?: AudioContext
  private node?: AudioWorkletNode
  private closed = false
  private current = phrase()
  private previewing = false
  private finalizing = false
  private preparing = false
  private noise = 45

  constructor(readonly live: boolean, private readonly language: string, private readonly events: Events) {}

  async start() {
    try {
      const stream = await navigator.mediaDevices.getUserMedia({
        audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true, autoGainControl: true },
      })
      if (this.closed) {
        stream.getTracks().forEach((track) => track.stop())
        return
      }
      this.stream = stream
      void window.odex.speechWarm().catch(() => {})
      for (const track of stream.getAudioTracks()) {
        track.onended = () => this.fail('Microphone disconnected. Reconnect it and try again.')
      }
      const ctx = this.context = new AudioContext({ sampleRate: 16_000 })
      await ctx.audioWorklet.addModule('/odex-mic.js')
      await ctx.resume()
      if (this.closed) return
      const node = this.node = new AudioWorkletNode(ctx, 'odex-microphone')
      node.port.onmessage = (event: MessageEvent<Int16Array>) => this.accept(event.data)
      node.onprocessorerror = () => this.fail('Microphone processing stopped. Start listening again.')
      ctx.createMediaStreamSource(stream).connect(node).connect(ctx.destination)
      this.events.ready()
    } catch (e) {
      this.fail((e as Error).name === 'NotAllowedError'
        ? 'Microphone access denied. Allow microphone access in Windows privacy settings and try again.'
        : 'Cannot start dictation. Check your microphone and Windows WebView2.')
    }
  }

  private release() {
    if (this.node) {
      this.node.port.onmessage = null
      this.node.port.close()
      this.node.disconnect()
      this.node = undefined
    }
    this.stream?.getTracks().forEach((track) => track.stop())
    this.stream = undefined
    if (this.context && this.context.state !== 'closed') void this.context.close()
    this.context = undefined
  }

  cancel() {
    this.closed = true
    this.current = phrase()
    this.release()
  }

  private fail(message: string) {
    if (this.closed) return
    this.cancel()
    this.events.error(message)
  }

  private accept(block: Int16Array) {
    if (this.closed || !this.stream) return
    const p = this.current
    const blocks = p.blocks
    blocks.push(block)
    this.events.meter(block, Math.floor(blocks.length / SECOND))

    // Energy marks candidate pauses. A blank recognition never starts a turn.
    let energy = 0
    for (const sample of block) energy += sample * sample
    const rms = Math.sqrt(energy / block.length)
    const speaking = rms > Math.max(135, Math.min(640, this.noise * 3))
    if (speaking) {
      // Let persistent room noise settle above the initial floor.
      this.noise = Math.min(215, this.noise + 3)
      if (p.candidate) {
        // A speculative final may already have flushed the native stream.
        p.candidate = undefined
        p.id = crypto.randomUUID()
        p.sent = 0
      }
      p.voiced++
      p.quiet = 0
    } else {
      this.noise += (rms - this.noise) * 0.08
      p.quiet++
      if (this.live && !p.voiced && blocks.length > LEAD) blocks.shift()
    }

    if (blocks.length >= LIMIT) {
      if (this.finalizing) this.fail('Voice processing fell behind. Try a shorter message.')
      else this.finish()
      return
    }
    if (this.live && p.voiced && !this.finalizing) {
      // Start final recognition 350 ms into a pause. Never submit before 850 ms.
      // More speech invalidates this pass and stays in the same utterance.
      if (p.quiet === START_FINAL && p.voiced >= 3 && !this.preparing) {
        this.preparing = true
        const id = p.id
        p.candidate = this.recognize(p).then((text) => {
          if (text && !this.closed && this.current === p && p.id === id) this.events.caption(text)
          return text
        }).catch(() => undefined).finally(() => { this.preparing = false })
      }
      if (p.quiet >= PAUSE) {
        this.finish()
        return
      }
    }

    // At most one preview is running. Slow PCs always pick up the newest audio,
    // never a queue of increasingly stale snapshots.
    if (!this.previewing && p.voiced >= 2 && p.quiet < START_FINAL && blocks.length - p.previewAt >= 5) {
      p.previewAt = blocks.length
      void this.preview(p)
    }
  }

  private async preview(p: Phrase) {
    this.previewing = true
    try {
      const id = p.id
      const end = p.blocks.length
      const result = await window.odex.speechPreview(encode(p.blocks.slice(p.sent)), this.live, this.language, id, p.sent * 1600)
      if (this.closed || this.current !== p || p.id !== id) return
      p.sent = result.reset ? 0 : end
      if (result.device) this.events.device(result.device)
      if (result.text && !p.candidate) this.events.caption(result.text)
    } catch {
      p.sent = 0
      // Predictions are optional. A final recognition error is shown to the user.
    } finally {
      this.previewing = false
    }
  }

  finish() {
    if (this.closed || this.finalizing) return
    const p = this.current
    this.current = phrase()
    if (!this.live) this.release()
    if (!p.blocks.length) {
      this.fail('No audio recorded. Try again.')
      return
    }
    this.finalizing = true
    this.events.finalizing(true)
    void this.complete(p)
  }

  private recognize(p: Phrase) {
    return window.odex.transcribe(encode(p.blocks), this.live, this.language, p.id)
  }

  private async complete(p: Phrase) {
    try {
      const candidate = await p.candidate
      if (this.closed) return
      const text = candidate ?? await this.recognize(p)
      if (this.closed) return
      if (text.trim() || !this.live) await this.events.result(text.trim())
      if (!this.closed && !this.current.voiced) this.events.caption('')
    } catch (e) {
      this.fail((e as Error).message || 'Could not transcribe the recording.')
    } finally {
      this.finalizing = false
      if (!this.closed) this.events.finalizing(false)
    }
  }
}
