import { useEffect, useRef, useState } from 'react'
import { Check, Mic, X } from 'lucide-react'
import { toast } from '@/lib/rpc'

type Capture = {
  stream?: MediaStream
  context?: AudioContext
  recorder?: MediaRecorder
  frame?: number
  timeout?: number
}

function release(c: Capture) {
  if (c.timeout != null) window.clearTimeout(c.timeout)
  if (c.frame != null) cancelAnimationFrame(c.frame)
  if (c.recorder?.state === 'recording') c.recorder.stop()
  c.stream?.getTracks().forEach((track) => track.stop())
  if (c.context && c.context.state !== 'closed') void c.context.close()
}

// Decode the WebView's recording locally, resampling into signed 16-bit mono.
async function pcm16(blob: Blob) {
  const rate = 16_000
  const decoder = new OfflineAudioContext(1, 1, rate)
  const decoded = await decoder.decodeAudioData(await blob.arrayBuffer())
  const samples = decoded.getChannelData(0).subarray(0, rate * 60)
  const data = new Int16Array(samples.length)
  for (let i = 0; i < samples.length; i++) data[i] = Math.round(Math.max(-1, Math.min(1, samples[i])) * 32767)
  let binary = ''
  const bytes = new Uint8Array(data.buffer)
  for (let i = 0; i < bytes.length; i += 8192) binary += String.fromCharCode(...bytes.subarray(i, i + 8192))
  return btoa(binary)
}

export function Dictation({ onActive, onText }: { onActive: (v: boolean) => void; onText: (v: string) => void }) {
  const active = useRef<Capture | null>(null)
  const [state, setState] = useState<'idle' | 'opening' | 'listening' | 'transcribing'>('idle')
  const [seconds, setSeconds] = useState(0)
  const meter = useRef<HTMLCanvasElement>(null)

  function cancel() {
    const c = active.current
    if (!c) return
    active.current = null
    release(c)
    onActive(false)
    setState('idle')
  }

  useEffect(() => {
    const clear = () => {
      const c = active.current
      active.current = null
      if (c) {
        release(c)
        onActive(false)
      }
    }
    const escape = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && active.current) {
        e.preventDefault()
        e.stopPropagation()
        clear()
        setState('idle')
      }
    }
    window.addEventListener('keydown', escape, true)
    window.addEventListener('pagehide', clear)
    return () => {
      window.removeEventListener('keydown', escape, true)
      window.removeEventListener('pagehide', clear)
      clear()
    }
  }, [onActive])

  function finish() {
    const c = active.current
    if (c?.recorder?.state !== 'recording') return
    setState('transcribing')
    release(c)
  }

  async function start() {
    if (active.current) return
    if (!navigator.mediaDevices?.getUserMedia || !window.MediaRecorder) {
      toast('Voice input requires microphone support in Windows WebView2.', 'error')
      return
    }
    const c: Capture = {}
    active.current = c
    onActive(true)
    setState('opening')
    setSeconds(0)
    try {
      c.stream = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true } })
      if (active.current !== c) return release(c)
      c.context = new AudioContext()
      const analyser = c.context.createAnalyser()
      analyser.fftSize = 512
      c.context.createMediaStreamSource(c.stream).connect(analyser)
      const frames = new Uint8Array(analyser.fftSize)
      const recorder = c.recorder = new MediaRecorder(c.stream)
      const chunks: Blob[] = []
      recorder.ondataavailable = (event) => { if (event.data.size) chunks.push(event.data) }
      recorder.onerror = () => {
        if (active.current !== c) return
        cancel()
        toast('Recording stopped. Check your microphone and retry.', 'error')
      }
      recorder.onstop = async () => {
        if (active.current !== c) return
        release(c)
        setState('transcribing')
        try {
          if (!chunks.length) throw new Error('No audio recorded. Try again.')
          const encoded = await pcm16(new Blob(chunks, { type: recorder.mimeType }))
          if (active.current !== c) return
          const text = await window.odex.transcribe(encoded)
          if (active.current === c && text.trim()) onText(text.trim())
        } catch (e) {
          if (active.current === c) toast((e as Error).message || 'Could not transcribe the recording.', 'error')
        } finally {
          if (active.current === c) cancel()
        }
      }
      recorder.start()
      setState('listening')
      const start = performance.now()
      c.timeout = window.setTimeout(finish, 60_000)
      let last = 0
      const draw = (now: number) => {
        if (active.current !== c || recorder.state !== 'recording') return
        c.frame = requestAnimationFrame(draw)
        if (now - last < 50) return
        last = now
        setSeconds(Math.floor((now - start) / 1000))
        const canvas = meter.current
        const ctx = canvas?.getContext('2d')
        if (!ctx || !canvas) return
        analyser.getByteTimeDomainData(frames)
        ctx.clearRect(0, 0, canvas.width, canvas.height)
        ctx.fillStyle = getComputedStyle(canvas).color
        for (let i = 0; i < 64; i++) {
          let peak = 0
          for (let j = i * 8; j < i * 8 + 8; j++) peak = Math.max(peak, Math.abs(frames[j] - 128))
          const height = Math.min(30, 2 + peak * 0.8)
          ctx.fillRect(i * 5, (32 - height) / 2, 3, height)
        }
      }
      c.frame = requestAnimationFrame(draw)
    } catch (e) {
      if (active.current !== c) return
      cancel()
      toast((e as Error).name === 'NotAllowedError'
        ? 'Microphone access denied. Allow microphone access in Windows privacy settings and try again.'
        : 'Cannot start dictation. Check that a microphone is connected and available.', 'error')
    }
  }

  if (state === 'idle') return (
    <button type="button" className="icon-btn voice-mic" aria-label="Dictate message" title="Dictate with Windows speech recognition · processed on this PC" onClick={() => void start()}>
      <Mic size={17} />
    </button>
  )

  return (
    <div className="voice-controls">
      <button type="button" className="icon-btn" aria-label="Cancel dictation" title="Cancel dictation (Esc)" onClick={cancel}><X size={17} /></button>
      <span role="status">{state === 'listening' ? 'Listening' : state === 'opening' ? 'Opening microphone…' : 'Transcribing locally…'}</span>
      {state === 'listening' && <>
        <canvas ref={meter} width={320} height={32} aria-hidden="true" />
        <span className="voice-time">0:{String(seconds).padStart(2, '0')}</span>
        <button type="button" className="send-btn" aria-label="Finish dictation" title="Insert transcript into draft" onClick={finish}><Check size={19} /></button>
      </>}
      {state !== 'listening' && <span className="spinner" />}
    </div>
  )
}
