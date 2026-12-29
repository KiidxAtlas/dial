// Where a board's pins go in its drawing. Shared by the Boards panel, the wiring card and tests.
import { dualRows, type LinkWire, type Pin, type Profile } from './boardProfiles.ts';

export type Side = 'left' | 'right';
export type Spot = { pin: Pin; side: Side; row: number };
/** `known`: the rows are the board's real layout. Otherwise they only list the pins. */
export type Placement = { spots: Spot[]; rows: number; known: boolean };
export type Point = [number, number];

/** `only` shortens a board of unknown layout to those pins, in one column on `side`. */
export function placePins(board: Profile, only?: ReadonlySet<string>, side: Side = 'right'): Placement {
  if (board.columns) {
    const byId = new Map(board.pins.map(p => [p.id, p]));
    const down = (ids: (string | null)[], at: Side) => ids.flatMap((id, row): Spot[] => id ? [{ pin: byId.get(id)!, side: at, row }] : []);
    return { rows: Math.max(board.columns[0].length, board.columns[1].length), known: true, spots: [...down(board.columns[0], 'left'), ...down(board.columns[1], 'right')] };
  }
  if (board.layout === 'dual') {
    const rows = dualRows(board.pins);
    return { rows: rows.length, known: true, spots: rows.flatMap(([l, r], row): Spot[] => [{ pin: l, side: 'left', row }, ...(r ? [{ pin: r, side: 'right' as const, row }] : [])]) };
  }
  const column = (pins: Pin[], at: Side) => pins.map((pin, row): Spot => ({ pin, side: at, row }));
  if (board.layout === 'row') return { rows: board.pins.length, known: true, spots: column(board.pins, side) };
  if (only) {
    const pins = board.pins.filter(p => only.has(p.id));
    return { rows: pins.length, known: false, spots: column(pins, side) };
  }
  const half = Math.ceil(board.pins.length / 2);
  return { rows: half, known: false, spots: [...column(board.pins.slice(0, half), 'left'), ...column(board.pins.slice(half), 'right')] };
}

/** The end of the drawing the USB port is at, when known. */
export const usbEnd = (board: Profile) => board.usbTop ? 'top' as const : board.usbBottom ? 'bottom' as const : undefined;

/** ESP32 boards print bare numbers, which mean little on their own. */
export const pinLabel = (pin: Pin) => /^\d+$/.test(pin.label) ? pin.id : pin.label;

/** What a pin is for beyond plain digital use, cut to whole functions that fit in `limit` characters. */
export function pinTags(pin: Pin, limit: number): string {
  if (pin.kind === 'ground') return '';
  const tags = pin.functions.filter(f => !f.startsWith('Digital in/out')).map(f => f.replace(/^Analog in \((.+)\)$/, '$1').replace(' (default)', ''));
  let out = '';
  for (const tag of tags) {
    const next = out ? `${out} · ${tag}` : tag;
    if (next.length > limit) break;
    out = next;
  }
  return out;
}

export const clip = (text: string, n: number) => text.length > n ? `${text.slice(0, Math.max(1, n - 1))}…` : text;
/** Row height: roomy for small boards, close for long headers. */
export const pitchFor = (rows: number) => rows <= 10 ? 26 : rows <= 16 ? 21 : 18;

/** A line through `points` with rounded corners. */
export function roundedPath(points: Point[], r = 5): string {
  let d = `M${points[0].join(' ')}`;
  for (let i = 1; i < points.length - 1; i++) {
    const [[ax, ay], [bx, by], [cx, cy]] = [points[i - 1], points[i], points[i + 1]];
    const before = Math.hypot(bx - ax, by - ay), after = Math.hypot(cx - bx, cy - by), k = Math.min(r, before / 2, after / 2);
    if (!k) continue;
    d += ` L${bx - (bx - ax) / before * k} ${by - (by - ay) / before * k} Q${bx} ${by} ${bx + (cx - bx) / after * k} ${by + (cy - by) / after * k}`;
  }
  return `${d} L${points.at(-1)!.join(' ')}`;
}

export type Body = { x: number; y: number; width: number; height: number; pitch: number; place: Placement };
export const rowY = (body: Body, row: number) => body.y + 8 + (row + .5) * body.pitch;
const LANE = 6;
/** Room the lanes need above the boards and beside them. */
export const LINK_MARGIN = 34;

/** Two boards side by side, and each wire routed around them so it never covers a pin's name. */
export function linkLayout(host: Profile, guest: Profile, wires: LinkWire[], width: number) {
  const places = [placePins(host, new Set(wires.map(w => w.from)), 'right'), placePins(guest, new Set(wires.map(w => w.to)), 'left')];
  const sideOf = (place: Placement, id: string) => place.spots.find(s => s.pin.id === id)?.side;
  // Lanes over the top for wires from the left side, and room between the two for every lane.
  const over = wires.filter(w => sideOf(places[0], w.from) === 'left').length;
  const left0 = Math.max(LINK_MARGIN, 12 + over * LANE), top0 = left0 + 6, right0 = wires.some(w => sideOf(places[1], w.to) === 'right') ? LINK_MARGIN : 6;
  const room = width - left0 - right0 - Math.max(52, 20 + wires.length * LANE);
  // A part has one short column of names, so a narrow panel gives the board more of the width.
  const part = guest.layout === 'row', guestSize = Math.min(part ? 88 : 124, room * (part ? .4 : .5)), hostSize = Math.min(124, room - guestSize);
  const body = (place: Placement, x: number, size: number, pitch = Math.min(22, pitchFor(place.rows)), y = top0): Body =>
    ({ x, y, width: size, height: place.rows * pitch + 34, pitch, place });
  const a = body(places[0], left0, hostSize), bx = width - right0 - guestSize;
  let b = body(places[1], bx, guestSize);
  if (part) {
    // Level with the pins it uses, half a row off so two wires never share a line.
    const at = wires.flatMap(w => places[0].spots.find(s => s.pin.id === w.from)?.row ?? []);
    const middle = at.reduce((sum, r) => sum + r, 0) / Math.max(1, at.length);
    const row = Math.min(Math.max(0, Math.round(middle - places[1].rows / 2)), Math.max(0, places[0].rows - places[1].rows));
    b = body(places[1], bx, guestSize, a.pitch, top0 + (row + .5) * a.pitch);
  }
  const found = wires.flatMap(wire => {
    const from = a.place.spots.find(s => s.pin.id === wire.from), to = b.place.spots.find(s => s.pin.id === wire.to);
    return from && to ? [{ wire, from, to }] : [];
  });
  const ranked = (side: Side, by: number) => found.filter(f => f.from.side === side).sort((x, y) => by * (x.from.row - y.from.row));
  const left = ranked('left', 1), right = ranked('right', -1);
  const routes = found.map(({ wire, from, to }) => {
    const fy = rowY(a, from.row), ty = rowY(b, to.row), points: Point[] = [];
    let gx: number;
    if (from.side === 'left') {
      const lane = left.findIndex(f => f.wire === wire), top = a.y - 14 - lane * LANE, x = a.x - 8 - lane * LANE;
      gx = b.x - 10 - lane * LANE;
      points.push([a.x, fy], [x, fy], [x, top], [gx, top]);
    } else {
      gx = a.x + a.width + 10 + right.findIndex(f => f.wire === wire) * LANE;
      points.push([a.x + a.width, fy], [gx, fy]);
    }
    if (to.side === 'left') points.push([gx, ty], [b.x, ty]);
    else {
      const lane = from.side === 'right' ? right.length - 1 - right.findIndex(f => f.wire === wire) : right.length + left.findIndex(f => f.wire === wire);
      const bottom = b.y + b.height + 8 + lane * LANE, x = b.x + b.width + 10 + lane * LANE;
      points.push([gx, bottom], [x, bottom], [x, ty], [b.x + b.width, ty]);
    }
    return { wire, points };
  });
  return { host: a, guest: b, routes, height: Math.max(a.y + a.height, b.y + b.height) + LINK_MARGIN };
}
