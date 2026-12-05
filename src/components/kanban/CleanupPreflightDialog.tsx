import { useMemo, useRef, useState } from 'react';
import { ConfirmationBoundary } from '../ConfirmationBoundary';
import type { CleanupInventory, CleanupPreflight } from '../../kanban/types';
import { AsyncButtonLabel } from '../AsyncButtonLabel';
import { handleDialogShortcut } from '../dialogShortcut';
import { errorMessage } from '../../appError';

export function cleanupSelections(entries: CleanupPreflight[], overrides: ReadonlySet<string>) {
  return entries
    .filter((entry) => !entry.blocked || (entry.override_available && overrides.has(entry.card_id)))
    .map((entry) => ({ ...entry, cleanup_anyway: overrides.has(entry.card_id) }));
}

export function CleanupPreflightEntry({ entry, cleanupAnyway = false, onCleanupAnywayChange }: {
  entry: CleanupPreflight;
  cleanupAnyway?: boolean;
  onCleanupAnywayChange?: (enabled: boolean) => void;
}) {
  return <section className={`cleanupPreflightEntry ${entry.blocked ? 'blocked' : 'eligible'}`}>
    <strong>#{entry.card_number} {entry.card_title}</strong>
    <div className="cleanupPreflightStatus">
      <span>{entry.merged ? 'Merged' : 'Not merged'}</span>
      <span>{entry.blocked ? 'Blocked' : 'Not blocked'}</span>
    </div>
    {entry.blocked && (entry.blockers.length > 0 || (entry.repairs ?? []).length > 0) && <ul className="cleanupPreflightBlockers">
      {entry.blockers.map((blocker) => <li key={blocker}><span>{blocker}</span></li>)}
      {(entry.repairs ?? []).map((repair) => <li key={repair.id}><small>{`${repair.label}: ${repair.effect}`}</small></li>)}
    </ul>}
    {entry.override_available && <label className="cleanupOverride">
      <input type="checkbox" checked={cleanupAnyway} onChange={(event) => onCleanupAnywayChange?.(event.target.checked)} />
      Cleanup anyway
    </label>}
  </section>;
}

export function CleanupPreflightDialog({ inventory, bulk = false, onCancel, onConfirm }: {
  inventory: CleanupInventory; bulk?: boolean; onCancel: () => void; onConfirm: (entries: CleanupPreflight[]) => Promise<void>;
}) {
  const [busy, setBusy] = useState(false);
  const busyRef = useRef(false);
  const [error, setError] = useState<string | null>(null);
  const [overrides, setOverrides] = useState<Set<string>>(() => new Set());
  const dialogRef = useRef<HTMLDivElement>(null);
  const confirmable = useMemo(() => cleanupSelections(inventory.entries, overrides), [inventory, overrides]);
  return <ConfirmationBoundary key={inventory.entries.map((entry) => `${entry.card_id}:${entry.workflow_revision}:${entry.environment_revision}`).join('|')}><div className="modalBackdrop" onMouseDown={busy ? undefined : onCancel}>
    <div ref={dialogRef} tabIndex={-1} className="modal cleanupPreflightModal" role="dialog" aria-modal="true" aria-labelledby="cleanup-preflight-title" onMouseDown={(event) => event.stopPropagation()} onKeyDown={(event) => {
      if (!(event.target as HTMLElement | null)?.closest?.('button, input')) handleDialogShortcut(event, true);
      event.stopPropagation();
      if (event.key === 'Escape') { event.preventDefault(); if (!busyRef.current) onCancel(); }
      if (event.key === 'Tab') {
        const controls = [...event.currentTarget.querySelectorAll<HTMLElement>('button:not(:disabled), input:not(:disabled)')];
        const first = controls[0];
        const last = controls.at(-1);
        if (!controls.length || event.target === event.currentTarget || event.target === (event.shiftKey ? first : last)) {
          event.preventDefault();
          (event.shiftKey ? last : first)?.focus();
        }
      }
    }}>
      <h2 id="cleanup-preflight-title">Confirm cleanup</h2>
      <div className="cleanupPreflightList dialogBody">{inventory.entries.map((entry) => <CleanupPreflightEntry
        key={entry.card_id}
        entry={entry}
        cleanupAnyway={overrides.has(entry.card_id)}
        onCleanupAnywayChange={(enabled) => setOverrides((current) => {
          const next = new Set(current);
          if (enabled) next.add(entry.card_id); else next.delete(entry.card_id);
          return next;
        })}
      />)}</div>
      <div className="modalActions">
        <button data-card-action="secondary" type="button" disabled={busy} onClick={onCancel}>Cancel</button>
        <button data-card-action="danger" className="danger primaryAction" type="button" disabled={busy || confirmable.length === 0} onClick={async () => { if (busyRef.current) return; busyRef.current = true; setBusy(true); setError(null); try { await onConfirm(confirmable); } catch (cause) { // Cleanup is revision-guarded and can be refused after the preflight was read.
            // Keep the dialog (and its evidence) open and say why, instead of
            // re-enabling the button with no explanation.
            setError(errorMessage(cause)); } finally { busyRef.current = false; setBusy(false); } }}>
          <AsyncButtonLabel idle={bulk ? `Clean up ${confirmable.length}` : 'Clean up'} busy="Cleaning up…" isBusy={busy} />
        </button>
      </div>
      {error && <div className="dialogSubmitError" role="alert">Cleanup refused: {error}</div>}
    </div>
  </div></ConfirmationBoundary>;
}
