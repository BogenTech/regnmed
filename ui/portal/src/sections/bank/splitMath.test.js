import test from "node:test";
import assert from "node:assert/strict";
import { invoiceAmount, leftToPlace, rowAmounts } from "./splitMath.js";

test("the untouched row takes the rest, also when the provider kept a fee", () => {
  const rows = [{ amount: "1 000,00" }, { amount: null }];
  assert.deepEqual(rowAmounts(rows, 97000), [100000, -3000]);
  assert.equal(leftToPlace(rows, 97000), 0);
});

test("typed rows leave what is missing, and text that is no amount is null", () => {
  assert.equal(leftToPlace([{ amount: "300" }, { amount: "150" }], 50000), 5000);
  assert.deepEqual(rowAmounts([{ amount: "300" }, { amount: "x" }], 50000), [30000, null]);
});

test("a picked invoice takes what is open on it, and never more than the money left", () => {
  // The first of several invoices in one payment, then the last one.
  assert.equal(invoiceAmount([{ amount: null }], 0, 375000, 125000), 125000);
  assert.equal(invoiceAmount([{ amount: "1 250,00" }, { amount: null }], 1, 375000, 250000), null);
  // A part payment.
  assert.equal(invoiceAmount([{ amount: null }], 0, 50000, 125000), null);
  // A payout already split: the whole invoice, so the rest is the fee.
  assert.equal(invoiceAmount([{ amount: "970,00" }, { amount: null }], 0, 97000, 100000), 100000);
});
