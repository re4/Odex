import { useApp, useRemovedServed } from '@/store/app'
import { call, toast } from '@/lib/rpc'
import * as A from '@/lib/actions'

/**
 * Shown when there is nothing to run on although an endpoint serves models: they were taken off
 * the model list. That is not "no endpoint", so say which models and put them back in one click.
 */
export function RemovedModelsBanner({ threadId }: { threadId?: string }) {
  const removed = useRemovedServed()
  if (!removed.length) return null
  const restore = async (key: string) => {
    try {
      await useApp.getState().restoreModel(key)
      // a thread that names a model which is gone gets this one; one without its own follows the default
      const s = useApp.getState()
      const own = threadId ? s.threads[threadId]?.thread.model : null
      if (threadId && own && !s.models.some((m) => m.key === own)) await call('thread/update', { threadId, model: key })
    } catch (e) {
      toast(`Could not restore the model: ${(e as Error).message}`, 'error')
    }
  }
  const shown = removed.slice(0, 3)
  return (
    <div className="banner info" style={{ borderRadius: 'var(--radius)', width: 'min(760px, 100%)', marginBottom: 8 }} role="status" aria-label="No model">
      <span className="grow small">
        No model to run on:{' '}
        {removed.length === 1 ? (
          <>
            <b>{removed[0].modelId}</b>, the only model {removed[0].providerName} serves, was removed from the model list.
          </>
        ) : (
          <>the {removed.length} models your endpoints serve were removed from the model list.</>
        )}
      </span>
      {shown.map((r) => (
        <button key={r.key} className="btn btn-sm btn-primary" onClick={() => void restore(r.key)}>
          Restore {r.modelId}
        </button>
      ))}
      <button className="btn btn-sm" onClick={() => A.openSettings('models')}>
        Models & endpoints
      </button>
    </div>
  )
}
