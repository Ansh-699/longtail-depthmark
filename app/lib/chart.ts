/**
 * The two-line chart as SVG path data: the sellable-weighted level, its
 * cap-weighted twin, and the area between them. Pure, so the embed can be
 * rendered on the server with no script.
 */

export interface Point {
  time: number;
  level: number;
  capLevel: number;
}

export interface Chart {
  width: number;
  height: number;
  /** `M x y L x y ...` */
  level: string;
  capLevel: string;
  /** The closed area between the two lines. */
  gap: string;
  min: number;
  max: number;
}

const round = (value: number) => Math.round(value * 100) / 100;

/** `null` with fewer than two usable points: there is no line to draw. */
export function chart(points: Point[], width = 640, height = 240, padding = 8): Chart | null {
  const usable = points.filter((p) => [p.time, p.level, p.capLevel].every(Number.isFinite)).sort((a, b) => a.time - b.time);
  if (usable.length < 2) return null;
  const values = usable.flatMap((p) => [p.level, p.capLevel]);
  const [min, max] = [Math.min(...values), Math.max(...values)];
  const [start, end] = [usable[0].time, usable[usable.length - 1].time];
  const x = (time: number) => round(padding + ((time - start) / (end - start || 1)) * (width - 2 * padding));
  // A flat series sits on the middle line.
  const y = (value: number) => round(max === min ? height / 2 : height - padding - ((value - min) / (max - min)) * (height - 2 * padding));
  const line = (pick: (p: Point) => number, from: Point[] = usable) => from.map((p, i) => `${i ? "L" : "M"}${x(p.time)} ${y(pick(p))}`).join(" ");
  const back = [...usable].reverse().map((p) => `L${x(p.time)} ${y(p.capLevel)}`).join(" ");
  return { width, height, level: line((p) => p.level), capLevel: line((p) => p.capLevel), gap: `${line((p) => p.level)} ${back} Z`, min, max };
}

/** Daily candle timestamps are UTC seconds. Keep missing dates visible as
 * wider gaps, never compress the time axis by counting array positions. */
export function windowPoints(points: Point[], days: number) {
  const ordered = points.filter((p) => [p.time, p.level, p.capLevel].every(Number.isFinite))
    .sort((a, b) => a.time - b.time);
  const last = ordered.at(-1);
  return last ? ordered.filter((p) => p.time >= last.time - (days - 1) * 86400) : [];
}

export function nearestIndex(points: Point[], fraction: number) {
  if (!points.length) return -1;
  const first = points[0].time;
  const target = first + fraction * (points.at(-1)!.time - first);
  return points.reduce((best, p, i) =>
    Math.abs(p.time - target) < Math.abs(points[best].time - target) ? i : best, 0);
}

export const candleDate = (seconds: number) =>
  new Date(seconds * 1000).toLocaleDateString("en-US", { timeZone: "UTC", month: "short", day: "numeric" });
