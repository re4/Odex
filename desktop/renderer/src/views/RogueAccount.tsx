import { useEffect, useRef, useState } from 'react'
import { ArrowUpRight, CheckCircle2, Loader2 } from 'lucide-react'
import type { RogueProfile } from '@/lib/bridge'
import { isRemote } from '@/lib/remote'
import { ROGUE_ID, ROGUE_KEYS } from '@/lib/rogue'
import { confirmDialog } from '@/lib/actions'
import { useApp } from '@/store/app'
import './rogue.css'

type Props = {
  onChoose?: (model: string) => void
  onBusy?: (busy: boolean) => void
  onLinked?: (linked: boolean) => void
  disabled?: boolean
}

export function RogueAccount({ onChoose, onBusy, onLinked, disabled }: Props) {
  const [profile, setProfile] = useState<RogueProfile | null>()
  const [action, setAction] = useState<'connect' | 'disconnect' | 'refresh' | null>(null)
  const [error, setError] = useState('')
  const pending = useRef(false)
  const provider = useApp(s => s.providers.find(p => p.id === ROGUE_ID))

  useEffect(() => {
    if (isRemote) return
    let alive = true
    void window.odex.rogue.account().then(account => {
      if (alive) setProfile(account)
    }).catch((e: Error) => { if (alive) setError(e.message) })
    return () => {
      alive = false
      if (pending.current) void window.odex.rogue.cancel()
    }
  }, [])

  useEffect(() => {
    if (profile !== undefined) onLinked?.(!!profile)
  }, [profile, onLinked])

  if (isRemote) return null

  const perform = async (kind: NonNullable<typeof action>) => {
    if (kind === 'disconnect' && !await confirmDialog('Disconnect RogueIntelligence?', 'Revoke this device’s key and remove its models and role assignments. Your other endpoints and keys will stay in place.', 'Disconnect', true)) return
    setAction(kind)
    onBusy?.(true)
    setError('')
    try {
      if (kind === 'disconnect') {
        await window.odex.rogue.disconnect()
        setProfile(null)
      }
      if (kind === 'connect') {
        pending.current = true
        const account = await window.odex.rogue.connect()
        if (!account) return
        setProfile(account)
      }
      const app = useApp.getState()
      if (kind === 'refresh') await app.refreshModels(true)
      await app.refreshModels()
      if (kind !== 'disconnect' && onChoose) {
        const model = useApp.getState().models.find(m => m.providerId === ROGUE_ID && m.available)
        if (model) onChoose(model.key)
        else setError('Your account is linked. No models are available yet. Check your access, then refresh.')
      }
    } catch (e) {
      setError((e as Error).message)
    } finally {
      pending.current = false
      setAction(null)
      onBusy?.(false)
    }
  }

  const waiting = action === 'connect'
  const status = provider?.health === 'healthy'
  return (
    <section className="rogue-account" aria-label="RogueIntelligence account">
      <div className="rogue-logo" aria-hidden="true" />
      <div className="rogue-description">
        <div className="row">
          <strong>RogueIntelligence</strong>
          {profile && status && <CheckCircle2 size={14} color="var(--success)" aria-label="Connected" />}
        </div>
        <div className="small muted" role="status">
          {waiting ? 'Approve in your browser to finish connecting.' : profile ? (
            <>{profile.email} · {profile.keyName}</>
          ) : 'Sign in with your browser. Odex creates and saves a key for this device.'}
        </div>
      </div>
      <div className="row rogue-actions">
        {waiting ? (
          <button className="btn" onClick={() => void window.odex.rogue.cancel()}><Loader2 size={14} className="spin" /> Cancel</button>
        ) : !profile ? (
          <button className="btn btn-primary" disabled={disabled || profile === undefined} onClick={() => void perform('connect')}>
            Connect RogueIntelligence <ArrowUpRight size={14} />
          </button>
        ) : onChoose ? (
          <button className="btn btn-primary" disabled={disabled || !!action} onClick={() => void perform('refresh')}>{status ? 'Use this account' : 'Refresh models'}</button>
        ) : (
          <>
            <button className="btn btn-ghost btn-sm" onClick={() => void window.odex.shell.openExternal(ROGUE_KEYS)}>Manage keys <ArrowUpRight size={13} /></button>
            <button className="btn btn-sm" disabled={!!action} onClick={() => void perform('disconnect')}>{action ? 'Disconnecting…' : 'Disconnect'}</button>
          </>
        )}
      </div>
      {error && <div className="small selectable" role="alert">{error}</div>}
    </section>
  )
}
