import { readFileSync } from 'node:fs';

/** The stylesheet sources, in cascade order.
 *
 * `src/styles.css` holds only the layer statement, the vendor import and the imports of
 * these parts, so anything that needs to read rules reads the parts instead. Keep this
 * list in the same order as the entry file.
 */
export const STYLESHEET_PARTS = [
  'foundation.css',
  'card-detail.css',
  'dialogs-terminal.css',
  'pi-diff.css',
  'states.css',
];

export function stylesheetSource() {
  return STYLESHEET_PARTS
    .map((name) => readFileSync(new URL(`../styles/${name}`, import.meta.url), 'utf8'))
    .join('\n');
}

/** The entry file, for tests that assert on the import list and layer order itself. */
export function stylesheetEntry() {
  return readFileSync(new URL('../styles.css', import.meta.url), 'utf8');
}
