import type { ThreadItem } from '@shared/index'

/** Relative coordinates stay accurate at every window size, even when replayed later. */
export function OdivePoint({ item }: { item: Extract<ThreadItem, { type: 'computerUse' }> }) {
  const marker = item.arguments
  if (!marker || typeof marker !== 'object' || Array.isArray(marker) || typeof marker.left !== 'number' || typeof marker.top !== 'number') return null
  const label = typeof marker.label === 'string' ? marker.label : 'Highlighted control'
  return (
    <figure className="odive-point">
      {item.afterImage && <div>
        <img src={item.afterImage} alt={`Location of ${label} in ${item.app || 'the window'}`} />
        <span style={{ left: `${marker.left * 100}%`, top: `${marker.top * 100}%` }} />
      </div>}
      <figcaption>{label}</figcaption>
    </figure>
  )
}
