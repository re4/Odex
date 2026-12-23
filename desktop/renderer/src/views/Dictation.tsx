import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { AudioLines, Check, Mic, MicOff, X } from 'lucide-react'
import { toast } from '@/lib/rpc'
import { SpeechSession } from '@/lib/speech'
import { useApp } from '@/store/app'

type Props = {
  onActive(active: boolean, live: boolean): void
  onPreview(text: string): void
  onText(text: string): void
  onLive?: (text: string) => Promise<boolean>
  liveDisabled?: boolean
}

export function Dictation(props: Props) {
  const callbacks = useRef(props)
  useLayoutEffect(() => { callbacks.current = props })
  const active = useRef<SpeechSession | null>(null)
  const [state, setState] = useState<'idle' | 'opening' | 'listening' | 'transcribing'>('idle')
  const [seconds, setSeconds] = useState(0)
  const [device, setDevice] = useState<'cpu' | 'vulkan'>()
  const language = useApp((s) => s.settings?.speechLanguage ?? 'auto')
  const meter = useRef<HTMLCanvasElement>(null)

  const cancel = useCallback(() => {
    const session = active.current
    if (!session) return
    active.current = null
    session.cancel()
    callbacks.current.onPreview('')
    callbacks.current.onActive(false, false)
    setState('idle')
  }, [])

  useEffect(() => {
    const escape = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && active.current) {
        e.preventDefault()
        e.stopPropagation()
        cancel()
      }
    }
    const hidden = () => { if (document.hidden) cancel() }
    window.addEventListener('keydown', escape, true)
    window.addEventListener('pagehide', cancel)
    document.addEventListener('visibilitychange', hidden)
    return () => {
      window.removeEventListener('keydown', escape, true)
      window.removeEventListener('pagehide', cancel)
      document.removeEventListener('visibilitychange', hidden)
      cancel()
    }
  }, [cancel])

  function start(live: boolean) {
    if (active.current) return
    if (!navigator.mediaDevices?.getUserMedia || !window.AudioWorkletNode) {
      toast('Voice input requires microphone support in Windows WebView2.', 'error')
      return
    }
    setDevice(undefined)
    const session = new SpeechSession(live, language, {
      ready: () => setState('listening'),
      device: setDevice,
      caption: (text) => callbacks.current.onPreview(text),
      finalizing: (value) => setState(value ? 'transcribing' : 'listening'),
      meter: (block, time) => {
        if (!live) setSeconds(time)
        const canvas = meter.current
        const ctx = canvas?.getContext('2d')
        if (!ctx || !canvas) return
        ctx.clearRect(0, 0, canvas.width, canvas.height)
        ctx.fillStyle = getComputedStyle(canvas).color
        for (let i = 0; i < 64; i++) {
          let peak = 0
          for (let j = i * 12; j < i * 12 + 12; j++) peak = Math.max(peak, Math.abs(block[j]))
          const height = Math.min(30, 2 + peak / 260)
          ctx.fillRect(i * 5, (32 - height) / 2, 3, height)
        }
      },
      result: async (text) => {
        if (!live) {
          if (text) callbacks.current.onText(text)
          cancel()
        } else if (!await callbacks.current.onLive?.(text) && active.current === session) {
          cancel()
        }
      },
      error: (message) => {
        cancel()
        toast(message, 'error')
      },
    })
    active.current = session
    callbacks.current.onActive(true, live)
    setState('opening')
    setSeconds(0)
    void session.start()
  }

  if (state === 'idle') return (
    <>
      <button type="button" className="icon-btn voice-mic" aria-label="Dictate message" title="Dictate offline with Nemotron 3.5" onClick={() => start(false)}>
        <Mic size={17} />
      </button>
      {props.onLive && (
        <button type="button" className="odive-live" aria-label="Start live voice" disabled={props.liveDisabled}
          title={props.liveDisabled ? 'Send or clear your draft to start live voice' : 'Automatically send each phrase after a pause. Listen until muted.'}
          onClick={() => start(true)}>
          <AudioLines size={16} /> Live voice
        </button>
      )}
    </>
  )

  if (active.current?.live) return (
    <div className="voice-controls live-voice">
      <span className="live-signal" />
      <span role="status">{state === 'opening' ? 'Opening mic…' : state === 'transcribing' ? 'Transcribing…' : 'Listening'}</span>
      <canvas ref={meter} width={320} height={32} aria-hidden="true" />
      <span className="xs subtle" title={`Nemotron 3.5 · ${language === 'auto' ? 'Detect language' : language} · Short phrases use the CPU`}>
        {device && (device === 'vulkan' ? 'GPU · ' : 'CPU · ')}Auto-send on pause
      </span>
      <button type="button" className="odive-live" aria-label="Mute live voice" title="Stop listening and discard unsent speech (Esc)" onClick={cancel}>
        <MicOff size={15} /> Mute
      </button>
    </div>
  )

  return (
    <div className="voice-controls">
      <button type="button" className="icon-btn" aria-label="Cancel dictation" title="Cancel dictation (Esc)" onClick={cancel}><X size={17} /></button>
      <span role="status">{state === 'listening' ? 'Listening' : state === 'opening' ? 'Opening microphone…' : 'Transcribing…'}</span>
      {state === 'listening' && <>
        <canvas ref={meter} width={320} height={32} aria-hidden="true" />
        <span className="voice-time">0:{String(seconds).padStart(2, '0')}</span>
        <button type="button" className="send-btn" aria-label="Finish dictation" title="Insert transcript into draft" onClick={() => active.current?.finish()}><Check size={19} /></button>
      </>}
      {state !== 'listening' && <span className="spinner" />}
    </div>
  )
}
