import test from "node:test";
import assert from "node:assert/strict";
import { leftToPlace, rowAmounts } from "./splitMath.js";

test("the untouched row takes the rest, also when the provider kept a fee", () => {
  const rows = [{ amount: "1 000,00" }, { amount: null }];
  assert.deepEqual(rowAmounts(rows, 97000), [100000, -3000]);
  assert.equal(leftToPlace(rows, 97000), 0);
});

test("typed rows leave what is missing, and text that is no amount is null", () => {
  assert.equal(leftToPlace([{ amount: "300" }, { amount: "150" }], 50000), 5000);
  assert.deepEqual(rowAmounts([{ amount: "300" }, { amount: "x" }], 50000), [30000, null]);
});
