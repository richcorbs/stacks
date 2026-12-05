/** Command failures, normalised for the UI.
 *
 * Commands return `{ kind, message, retryable, reload }`. The message is the same copy the
 * app always showed; the class is what lets a surface decide what to do instead of parsing
 * English: `reload` means the card moved under the action, `retryable` means try again,
 * `blocked` means a human must clear the named blocker.
 */

export type AppErrorKind = 'conflict' | 'blocked' | 'transient' | 'invalid' | 'internal';

export type AppErrorInfo = {
  kind: AppErrorKind;
  message: string;
  retryable: boolean;
  reload: boolean;
};

const KINDS: AppErrorKind[] = ['conflict', 'blocked', 'transient', 'invalid', 'internal'];

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null;
}

/** Whatever a rejection carried, as one shape. Always safe to render. */
export function appErrorInfo(error: unknown): AppErrorInfo {
  if (isRecord(error)) {
    const message = typeof error.message === 'string' ? error.message : null;
    const kind = KINDS.includes(error.kind as AppErrorKind) ? (error.kind as AppErrorKind) : null;
    if (message !== null) {
      return {
        kind: kind ?? 'internal',
        message,
        retryable: typeof error.retryable === 'boolean' ? error.retryable : kind === 'transient',
        reload: typeof error.reload === 'boolean' ? error.reload : kind === 'conflict',
      };
    }
  }
  if (error instanceof Error) {
    return { kind: 'internal', message: error.message, retryable: false, reload: false };
  }
  return { kind: 'internal', message: String(error), retryable: false, reload: false };
}

/** The text a surface shows. Identical to what the old `String(error)` produced for strings. */
export function errorMessage(error: unknown): string {
  return appErrorInfo(error).message;
}

/** True when re-reading the card and retrying is the right response. */
export function errorNeedsReload(error: unknown): boolean {
  return appErrorInfo(error).reload;
}

/** True when retrying the same action can succeed without changing anything. */
export function errorIsRetryable(error: unknown): boolean {
  return appErrorInfo(error).retryable;
}
