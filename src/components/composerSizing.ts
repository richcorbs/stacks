/** Composer textarea sizing, kept out of the view.
 *
 * The composer grows with its text and never beyond the room the conversation leaves. The
 * measurement runs against a detached mirror inside a closed shadow root, so the real,
 * focused textarea is only ever written with a settled height — writing to it directly on
 * every keystroke collapsed the caret to the end of the text.
 */

export const COMPOSER_MIN_HEIGHT = 23;

/** A computed length, or 0. `Number.parseFloat('')` is `NaN`, and one `NaN` turns the
 * whole height calculation into `NaNpx`, which the browser ignores silently. */
function px(value: string): number {
  const parsed = Number.parseFloat(value);
  return Number.isFinite(parsed) ? parsed : 0;
}
const composerMirrors = new WeakMap<HTMLTextAreaElement, HTMLTextAreaElement>();

/**
 * Measure the height the composer's text needs without collapsing the real,
 * focused textarea. A detached mirror is updated off-screen and measured; the
 * input itself is only ever written with a settled target height.
 */
export function composerContentHeight(input: HTMLTextAreaElement): number {
  const doc = input.ownerDocument;
  if (!doc?.createElement || !doc.body) return input.scrollHeight;
  const computed = doc.defaultView?.getComputedStyle(input);
  if (!computed) return input.scrollHeight;
  const paddingLeft = px(computed.paddingLeft);
  const paddingRight = px(computed.paddingRight);
  const paddingTop = px(computed.paddingTop);
  const paddingBottom = px(computed.paddingBottom);
  let mirror = composerMirrors.get(input);
  if (!mirror?.isConnected) {
    // Keep the mirror inside a closed shadow root: it is a second textarea for
    // layout purposes, but must not become another queryable/visible field.
    const host = doc.createElement('div');
    host.setAttribute('aria-hidden', 'true');
    host.style.cssText = 'position:fixed;top:0;left:-10000px;width:0;height:0;visibility:hidden;pointer-events:none;z-index:-1;overflow:visible;';
    const shadow = host.attachShadow({ mode: 'closed' });
    mirror = doc.createElement('textarea');
    mirror.rows = 1;
    mirror.readOnly = true;
    mirror.tabIndex = -1;
    mirror.setAttribute('aria-hidden', 'true');
    mirror.style.cssText = 'display:block;box-sizing:content-box;border:0;margin:0;resize:none;overflow:hidden;min-height:0;max-height:none;height:auto;';
    shadow.appendChild(mirror);
    (input.parentElement ?? doc.body).appendChild(host);
    composerMirrors.set(input, mirror);
  }
  mirror.style.width = `${Math.max(1, input.clientWidth - paddingLeft - paddingRight)}px`;
  mirror.style.padding = `${paddingTop}px ${paddingRight}px ${paddingBottom}px ${paddingLeft}px`;
  mirror.style.fontFamily = computed.fontFamily;
  mirror.style.fontSize = computed.fontSize;
  mirror.style.fontWeight = computed.fontWeight;
  mirror.style.fontStyle = computed.fontStyle;
  mirror.style.fontVariant = computed.fontVariant;
  mirror.style.fontStretch = computed.fontStretch;
  mirror.style.fontKerning = computed.fontKerning;
  mirror.style.lineHeight = computed.lineHeight;
  mirror.style.letterSpacing = computed.letterSpacing;
  mirror.style.wordSpacing = computed.wordSpacing;
  mirror.style.textTransform = computed.textTransform;
  mirror.style.textIndent = computed.textIndent;
  mirror.style.textRendering = computed.textRendering;
  mirror.style.whiteSpace = computed.whiteSpace;
  mirror.style.wordBreak = computed.wordBreak;
  mirror.style.overflowWrap = computed.overflowWrap;
  mirror.style.tabSize = computed.tabSize;
  mirror.value = input.value;
  return mirror.scrollHeight;
}

export function resizeComposerInput(input: HTMLTextAreaElement): boolean {
  const pane = input.closest<HTMLElement>('.piGuiPane');
  const conversation = pane?.querySelector<HTMLElement>(':scope > .piGuiConversation');
  const currentHeight = Math.max(COMPOSER_MIN_HEIGHT, input.offsetHeight);
  let availableGrowth = 0;
  if (conversation) {
    const style = getComputedStyle(conversation);
    const verticalPadding = px(style.paddingTop) + px(style.paddingBottom);
    availableGrowth = Math.max(0, conversation.clientHeight - verticalPadding);
  }
  const maxHeight = Math.max(COMPOSER_MIN_HEIGHT, currentHeight + availableGrowth);
  const contentHeight = composerContentHeight(input);
  const height = Math.min(contentHeight, maxHeight);
  const overflowY = contentHeight > maxHeight ? 'auto' : 'hidden';
  const heightValue = `${height}px`;
  const maxHeightValue = `${maxHeight}px`;
  const heightChanged = input.style.height !== heightValue;
  if (heightChanged) input.style.height = heightValue;
  if (input.style.maxHeight !== maxHeightValue) input.style.maxHeight = maxHeightValue;
  if (input.style.overflowY !== overflowY) input.style.overflowY = overflowY;
  return heightChanged;
}
