import { test } from "node:test";
import assert from "node:assert/strict";
import { registeredOn, vatCode } from "./privateMath.js";

test("the registration that applied on the date decides", () => {
  const history = [
    { valid_from: "2026-07-01", mva_registrert: true },
    { valid_from: "2025-01-01", mva_registrert: false },
  ];
  assert.equal(registeredOn(history, "2026-06-30"), false);
  assert.equal(registeredOn(history, "2026-07-01"), true);
  assert.equal(registeredOn(history, "2024-12-31"), false);
  assert.equal(registeredOn(undefined, "2026-07-01"), false);
});

test("an unanswered VAT question is never an answer", () => {
  const q = { inKind: true, registered: true, rate: "31" };
  assert.equal(vatCode({ ...q, taxable: "" }), undefined);
  assert.equal(vatCode({ ...q, taxable: "ja" }), "31");
  assert.equal(vatCode({ ...q, taxable: "nei" }), "6");
  assert.equal(vatCode({ ...q, registered: false, taxable: "ja" }), null);
  assert.equal(vatCode({ ...q, inKind: false, taxable: "ja" }), null);
});
