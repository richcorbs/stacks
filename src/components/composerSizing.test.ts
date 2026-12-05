// @vitest-environment jsdom
import { describe, expect, it, beforeEach } from 'vitest';
import { COMPOSER_MIN_HEIGHT, composerContentHeight, resizeComposerInput } from './composerSizing';

/** The composer grows with its text and never past the room the conversation leaves. */
function harness({ conversationHeight = 200, textHeight = 40 }: { conversationHeight?: number; textHeight?: number } = {}) {
  document.body.innerHTML = `
    <div class="piGuiPane">
      <div class="piGuiConversation"></div>
      <textarea class="piComposerInput"></textarea>
    </div>`;
  const conversation = document.querySelector<HTMLElement>('.piGuiConversation')!;
  const input = document.querySelector<HTMLTextAreaElement>('.piComposerInput')!;
  Object.defineProperty(conversation, 'clientHeight', { configurable: true, value: conversationHeight });
  Object.defineProperty(input, 'offsetHeight', { configurable: true, value: COMPOSER_MIN_HEIGHT });
  Object.defineProperty(input, 'clientWidth', { configurable: true, value: 300 });
  // jsdom performs no layout, so the measured text height is supplied.
  Object.defineProperty(HTMLTextAreaElement.prototype, 'scrollHeight', {
    configurable: true,
    get() { return textHeight; },
  });
  return { input, conversation };
}

describe('composer sizing', () => {
  beforeEach(() => {
    document.body.innerHTML = '';
  });

  it('starts at the minimum height and grows to the text height', () => {
    const { input } = harness({ textHeight: 60 });
    expect(resizeComposerInput(input)).toBe(true);
    expect(input.style.height).toBe('60px');
    expect(input.style.overflowY).toBe('hidden');
  });

  it('stops at the room the conversation leaves and scrolls instead', () => {
    const { input } = harness({ conversationHeight: 40, textHeight: 400 });
    resizeComposerInput(input);
    // The minimum plus the available conversation height.
    expect(input.style.height).toBe(`${COMPOSER_MIN_HEIGHT + 40}px`);
    expect(input.style.maxHeight).toBe(`${COMPOSER_MIN_HEIGHT + 40}px`);
    expect(input.style.overflowY).toBe('auto');
  });

  it('measures without touching the visible textarea value or selection', () => {
    const { input } = harness();
    input.value = 'hello world';
    input.setSelectionRange(2, 2);
    resizeComposerInput(input);
    expect(input.value).toBe('hello world');
    expect(input.selectionStart).toBe(2);
    // The mirror is a second textarea inside a closed shadow root: never queryable here.
    expect(document.querySelectorAll('textarea')).toHaveLength(1);
  });

  it('reports whether the height actually changed', () => {
    const { input } = harness({ textHeight: 60 });
    expect(resizeComposerInput(input)).toBe(true);
    expect(resizeComposerInput(input)).toBe(false);
  });

  it('falls back to the element height when no document is available', () => {
    const { input } = harness();
    Object.defineProperty(input, 'ownerDocument', { configurable: true, value: null });
    Object.defineProperty(input, 'scrollHeight', { configurable: true, value: 33 });
    expect(composerContentHeight(input)).toBe(33);
  });
});
