import { describe, expect, it } from 'vitest';
import { appErrorInfo, errorIsRetryable, errorMessage, errorNeedsReload } from './appError';

/** Commands fail with `{ kind, message, retryable, reload }`; surfaces read that shape. */
describe('command error shape', () => {
  it('reads the class the command sent', () => {
    const conflict = appErrorInfo({ kind: 'conflict', message: 'Card changed; reload', retryable: false, reload: true });
    expect(conflict).toEqual({ kind: 'conflict', message: 'Card changed; reload', retryable: false, reload: true });
    expect(errorNeedsReload({ kind: 'conflict', message: 'x', reload: true })).toBe(true);
    expect(errorIsRetryable({ kind: 'transient', message: 'x', retryable: true })).toBe(true);
  });

  it('derives the flags when they are missing but the class is known', () => {
    expect(appErrorInfo({ kind: 'conflict', message: 'moved' })).toMatchObject({ reload: true, retryable: false });
    expect(appErrorInfo({ kind: 'transient', message: 'timeout' })).toMatchObject({ retryable: true, reload: false });
  });

  it('still renders plain strings and Errors exactly as before', () => {
    expect(errorMessage('Approval failed: worktree is not clean')).toBe('Approval failed: worktree is not clean');
    expect(errorMessage(new Error('boom'))).toBe('boom');
    expect(errorMessage(undefined)).toBe('undefined');
    expect(appErrorInfo('text')).toEqual({ kind: 'internal', message: 'text', retryable: false, reload: false });
  });

  it('never loses the message for an unexpected object', () => {
    expect(errorMessage({ message: 'from rust', kind: 'weird' })).toBe('from rust');
    expect(appErrorInfo({ message: 'from rust', kind: 'weird' }).kind).toBe('internal');
  });
});
