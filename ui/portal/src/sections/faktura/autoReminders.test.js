import test from "node:test";
import assert from "node:assert/strict";
import { reviewHref, splitDue } from "./autoReminders.js";

const due = (id, ...reasons) => ({ invoice_id: id, steg: "purring", holds: reasons.map((reason) => ({ reason })) });

test("a due step is ready, waiting or paused, never two of them", () => {
  const { ready, waiting, paused } = splitDue([
    due("a"),
    due("b", "above_limit"),
    due("c", "above_limit", "paused"),
  ]);
  assert.deepEqual([ready, waiting, paused].map((l) => l.map((d) => d.invoice_id)), [["a"], ["b"], ["c"]]);
});

test("the form opens only when a reminder is the next thing to do", () => {
  assert.equal(reviewHref("x", due("b", "above_limit")), "#/c/x/faktura/b?purring=purring");
  assert.equal(reviewHref("x", due("b", "above_limit", "unmatched_payment")), "#/c/x/faktura/b");
  for (const reason of ["invoice_not_sent", "foreign_currency", "small_amount"])
    assert.equal(reviewHref("x", due("b", reason)), "#/c/x/faktura/b");
  assert.equal(reviewHref("x", due("b")), "#/c/x/faktura/b");
});
