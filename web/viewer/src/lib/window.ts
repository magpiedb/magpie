// Which rows of a long span tree are drawn. Every row has the same height.

/** A tree of at most this many rows draws all of them: Ctrl+F of the browser finds them all. */
export const DRAW_ALL = 500;
/** The part to draw starts and ends at a multiple of this, so that a small scroll changes nothing. */
const STEP = 10;

/** Rows `from` (inside) to `to` (outside). */
export type Part = [from: number, to: number];

/** The first row that is visible, at least in part, `top` px below the start of the rows. */
export function firstVisible(count: number, top: number, rowHeight: number): number {
  return Math.max(0, Math.min(count - 1, Math.floor(top / rowHeight)));
}

/** The rows in the visible `height` px at `top`, and as many again above and below. */
export function near(count: number, top: number, height: number, rowHeight: number): Part {
  const from = Math.floor((top - height) / rowHeight / STEP) * STEP;
  const to = Math.ceil((top + 2 * height) / rowHeight / STEP) * STEP;
  const end = Math.max(0, Math.min(count, to));
  return [Math.max(0, Math.min(end, from)), end];
}

/**
 * The parts to draw, in order and with no row twice: `view`, and the selected row (-1: none) with the rows next to
 * it, where an arrow key goes.
 */
export function drawn(count: number, view: Part, selected: number): Part[] {
  const from = Math.max(0, Math.min(count, view[0]));
  const to = Math.max(from, Math.min(count, view[1]));
  const pin: Part = [Math.max(0, selected - 1), Math.min(count, selected + 2)];
  const parts = ([[from, to], pin] as Part[]).filter(([a, b]) => a < b).sort((a, b) => a[0] - b[0]);
  if (parts.length < 2 || parts[1][0] > parts[0][1]) return parts;
  return [[parts[0][0], Math.max(parts[0][1], parts[1][1])]];
}
