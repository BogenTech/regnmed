import { test } from "node:test";
import assert from "node:assert/strict";
import {
  hasLeft,
  leavesBeforeNextPayday,
  nextPeriod,
  slipFilename,
  startingZone,
  startsTicked,
  statementFilename,
  waitingRun,
} from "./periode.js";

test("the form offers the month after the latest run", () => {
  const runs = [
    { ar: 2026, maned: 5 },
    { ar: 2026, maned: 6 },
  ];
  assert.deepEqual(nextPeriod(runs, "2026-11-14"), { year: 2026, month: 7 });
});

test("December rolls over into January of the next year", () => {
  assert.deepEqual(nextPeriod([{ ar: 2025, maned: 12 }], "2026-01-10"), { year: 2026, month: 1 });
});

test("a reversed month comes first, until a run has taken over for it", () => {
  const runs = [
    { id: "b", ar: 2026, maned: 11, sone: "I" },
    { id: "a", ar: 2026, maned: 10, sone: "IV", utbetalt_dato: "2026-10-25", tilbakefort: {} },
  ];
  assert.deepEqual(nextPeriod(runs, "2026-12-01"), { year: 2026, month: 10 });
  assert.equal(waitingRun(runs).id, "a");
  assert.equal(startingZone([runs[1]]), "");

  const corrected = [...runs, { id: "c", ar: 2026, maned: 10, sone: "I", erstatter_kjoring: "a" }];
  assert.equal(waitingRun(corrected), null);
  assert.deepEqual(nextPeriod(corrected, "2026-12-01"), { year: 2026, month: 12 });
});

test("with no run yet, the current month", () => {
  assert.deepEqual(nextPeriod([], "2026-11-14"), { year: 2026, month: 11 });
});

test("a company's first run starts with no zone chosen", () => {
  assert.equal(startingZone([]), "");
});

test("a later run inherits the zone of the latest run", () => {
  const runs = [
    { ar: 2026, maned: 5, sone: "I" },
    { ar: 2026, maned: 10, sone: "IV" },
    { ar: 2025, maned: 12, sone: "II" },
  ];
  assert.equal(startingZone(runs), "IV");
});

test("a month run again starts with the people of the undone run", () => {
  const undone = { ansatte: [{ employee_id: "kari" }, { employee_id: "left-since" }] };
  assert.equal(startsTicked("kari", false, undone), true);
  assert.equal(startsTicked("left-out", false, undone), false);
  assert.equal(startsTicked("left-since", true, undone), true);
  assert.equal(startsTicked("kari", false, null), true);
  assert.equal(startsTicked("left-since", true, null), false);

  // Left in November: gone from a new run, still paid in October's rerun.
  assert.equal(hasLeft("2026-11-15", "2026-11", "2026-12-28", null), true);
  assert.equal(hasLeft("2026-11-15", "2026-10", "2026-12-28", undone), false);
  assert.equal(hasLeft("2026-11-15", "2026-12", "2026-12-28", undone), true);
  assert.equal(hasLeft(null, "2026-12", "2026-12-28", null), false);
});

test("holiday pay falls due on the last payday before leaving", () => {
  assert.equal(leavesBeforeNextPayday("2026-04-30", "2026-04-20"), true);
  assert.equal(leavesBeforeNextPayday("2026-10-31", "2026-06-20"), false);
  assert.equal(leavesBeforeNextPayday("2027-01-05", "2026-12-20"), true);
  assert.equal(leavesBeforeNextPayday("2027-01-20", "2026-12-20"), false);
  // Month-end payers: 28 February is followed by 31 March.
  assert.equal(leavesBeforeNextPayday("2026-03-30", "2026-02-28"), true);
  assert.equal(leavesBeforeNextPayday("2026-03-31", "2026-02-28"), false);
  assert.equal(leavesBeforeNextPayday("2026-02-27", "2026-01-30"), true);
  assert.equal(leavesBeforeNextPayday(null, "2026-01-30"), false);
});

test("payslip files are named by month and person", () => {
  assert.equal(slipFilename(2026, 6, "Kari Utvikler"), "lonnsslipp-2026-06-kari-utvikler.pdf");
  assert.equal(slipFilename(2026, 12, "Bjørn Ås-Lie"), "lonnsslipp-2026-12-bjorn-as-lie.pdf");
  assert.equal(statementFilename(2026, "Bjørn Ås-Lie"), "sammenstilling-2026-bjorn-as-lie.pdf");
});
