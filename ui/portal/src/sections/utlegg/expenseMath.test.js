import { test } from "node:test";
import assert from "node:assert/strict";
import { mileage, nights, parseKm, vatShares } from "./expenseMath.js";

test("mileage matches the core: 120 km at 5,30 with 3,50 tax-free", () => {
  assert.deepEqual(mileage(120, 530, 350), { amount: 63600, taxFree: 42000, taxable: 21600 });
});

test("the tax-free part never exceeds the amount", () => {
  assert.deepEqual(mileage(10, 300, 350), { amount: 3000, taxFree: 3000, taxable: 0 });
});

test("km are whole and positive, or nothing", () => {
  assert.equal(parseKm("120"), 120);
  assert.equal(parseKm(" 7 "), 7);
  for (const bad of ["", "0", "12,5", "12 km", "-3", null]) assert.equal(parseKm(bad), null, bad);
});


test("the døgn with a night follow the core's rule", () => {
  // Two full døgn and 6 hours: the third is the part døgn.
  assert.deepEqual(nights("2026-03-02T08:00", "2026-03-04T14:00", true, 3), [true, true, "optional"]);
  // A short trip with an overnight stay has one døgn, with its night.
  assert.deepEqual(nights("2026-03-02T18:00", "2026-03-03T10:00", true, 1), [true]);
  assert.deepEqual(nights("2026-03-02T08:00", "2026-03-02T20:00", false, 1), [false]);
  // The night between the 28th and 29th of March changes the clocks, and
  // still counts as a whole døgn.
  assert.deepEqual(nights("2026-03-28T08:00", "2026-03-29T08:00", true, 1), [true]);
});

test("a receipt split by VAT rate is always the whole receipt", () => {
  const food = { mva_kode: "11", belop_ore: 11500 };
  const goods = { mva_kode: "1", belop_ore: 12500 };
  // The rest is booked without a deduction.
  assert.deepEqual(vatShares({ 1: 12500, 11: 11500, 13: null }, 30000), {
    shares: [goods, food, { belop_ore: 6000 }],
    rest: 6000,
    ok: true,
  });
  assert.deepEqual(vatShares({ 1: 12500, 11: 11500, 13: null }, 24000).shares, [goods, food]);
  assert.equal(vatShares({ 1: 12500, 11: 11500, 13: null }, 20000).ok, false);
  assert.equal(vatShares({ 1: -100, 11: 11500, 13: null }, 20000).ok, false);
});
