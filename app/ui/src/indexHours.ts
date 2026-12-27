/** Pure helpers for "Index only at set hours" (Settings → Indexing): the schedule uses minutes
 *  after midnight (as the backend stores it); the settings controls show and parse "HH:MM". */
import type { IndexHours } from "./types.ts";

const DAY = 1440;

/** Normalize any minute count into 0..1439. */
export function clampMinute(minute: number): number {
  return ((Math.round(minute) % DAY) + DAY) % DAY;
}

/** "HH:MM" for a minute after midnight (e.g. 60 -> "01:00"). */
export function timeText(minute: number): string {
  const m = clampMinute(minute);
  return `${String(Math.floor(m / 60)).padStart(2, "0")}:${String(m % 60).padStart(2, "0")}`;
}

/** Minutes after midnight for "HH:MM", or null when it is not a valid time of day. */
export function parseTimeText(text: string): number | null {
  const m = /^(\d{1,2}):(\d{2})$/.exec(text.trim());
  if (!m) return null;
  const h = Number(m[1]), min = Number(m[2]);
  if (h > 23 || min > 59) return null;
  return h * 60 + min;
}

/** Is `minute` inside the set hours? Ignores `on`; equal start and end mean all day. */
export function indexHoursContains(h: IndexHours, minute: number): boolean {
  const start = clampMinute(h.start), end = clampMinute(h.end), m = clampMinute(minute);
  if (start === end) return true;
  return start < end ? m >= start && m < end : m >= start || m < end;
}

/** Should indexing be held right now? Never when the switch is off. */
export function indexHoursBlocks(h: IndexHours, minute: number): boolean {
  return h.on && !indexHoursContains(h, minute);
}

/** One line saying when the saved hours run (for the settings row). */
export function indexHoursText(h: IndexHours): string {
  const start = clampMinute(h.start), end = clampMinute(h.end);
  if (start === end) return "All day";
  return start < end ? `${timeText(start)} to ${timeText(end)}` : `Overnight, ${timeText(start)} to ${timeText(end)}`;
}
