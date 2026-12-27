// Run: npm test   (node's built-in runner; Node 22.6+ strips the types)
import { test } from "node:test";
import assert from "node:assert/strict";
import { indexHoursBlocks, indexHoursContains, indexHoursText, parseTimeText, timeText } from "./indexHours.ts";

test("time text and parsing round-trip HH:MM", () => {
  assert.equal(timeText(60), "01:00");
  assert.equal(timeText(22 * 60 + 30), "22:30");
  assert.equal(timeText(1439), "23:59");
  assert.equal(timeText(1440 + 90), "01:30");
  assert.equal(timeText(-30), "23:30");
  assert.equal(parseTimeText("01:00"), 60);
  assert.equal(parseTimeText(" 7:05 "), 7 * 60 + 5);
  assert.equal(parseTimeText("24:00"), null);
  assert.equal(parseTimeText("12:60"), null);
  assert.equal(parseTimeText("noon"), null);
  for (const m of [0, 60, 13 * 60 + 7, 1439]) assert.equal(parseTimeText(timeText(m)), m);
});

test("index hours wrap across midnight and equal times mean all day", () => {
  const night = { on: true, start: 60, end: 420 };
  assert.equal(indexHoursContains(night, 60), true);
  assert.equal(indexHoursContains(night, 419), true);
  assert.equal(indexHoursContains(night, 59), false);
  assert.equal(indexHoursContains(night, 420), false);
  const across = { on: true, start: 22 * 60, end: 6 * 60 };
  assert.equal(indexHoursContains(across, 22 * 60), true);
  assert.equal(indexHoursContains(across, 23 * 60 + 59), true);
  assert.equal(indexHoursContains(across, 0), true);
  assert.equal(indexHoursContains(across, 5 * 60 + 59), true);
  assert.equal(indexHoursContains(across, 6 * 60), false);
  assert.equal(indexHoursContains(across, 12 * 60), false);
  const allDay = { on: true, start: 300, end: 300 };
  for (const m of [0, 1, 299, 300, 1439]) assert.equal(indexHoursContains(allDay, m), true);
});

test("off keeps the hours but never holds indexing", () => {
  const h = { on: false, start: 60, end: 420 };
  assert.equal(indexHoursBlocks(h, 0), false);
  assert.equal(indexHoursBlocks(h, 12 * 60), false);
  assert.equal(indexHoursBlocks({ ...h, on: true }, 0), true);
  assert.equal(indexHoursBlocks({ ...h, on: true }, 300), false);
  assert.equal(indexHoursBlocks({ on: true, start: 60, end: 420 }, 60), false);
});

test("indexHoursText describes day, range and overnight", () => {
  assert.equal(indexHoursText({ on: true, start: 60, end: 420 }), "01:00 to 07:00");
  assert.equal(indexHoursText({ on: true, start: 22 * 60, end: 6 * 60 }), "Overnight, 22:00 to 06:00");
  assert.equal(indexHoursText({ on: true, start: 300, end: 300 }), "All day");
});
