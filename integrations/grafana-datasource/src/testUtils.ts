/**
 * Grafana's Combobox draws only the options that fit its list (a virtual list that reads clientHeight and
 * clientWidth). jsdom gives every element the size 0, so give elements a size for the editor tests.
 */
export function giveElementsASize() {
  Object.defineProperty(HTMLElement.prototype, 'clientHeight', { configurable: true, get: () => 300 });
  Object.defineProperty(HTMLElement.prototype, 'clientWidth', { configurable: true, get: () => 300 });
}

/**
 * The text of the <label> whose `for` is the element's id. Grafana 12.3's Combobox reads no aria-label (only `id` and
 * `aria-labelledby`): there a combobox has a name only through a label linked to its id.
 */
export function linkedLabel(el: HTMLElement): string | undefined {
  if (!el.id) {
    return undefined;
  }
  return Array.from(document.querySelectorAll('label')).find((l) => l.htmlFor === el.id)?.textContent ?? undefined;
}
