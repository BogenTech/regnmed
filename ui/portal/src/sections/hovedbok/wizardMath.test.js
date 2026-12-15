import { test } from "node:test";
import assert from "node:assert/strict";
import { purchaseAccount, wizardLines } from "./wizardMath.js";

test("a purchase with VAT debits cost and VAT and credits the money", () => {
  const lines = wizardLines({ grossOre: 125_000, vatCode: "1", account: "6995", moneyAccount: "1920" });
  assert.deepEqual(
    lines.map((l) => [l.account, l.amount_ore, l.vat_code]),
    [
      ["6995", 100_000, "1"],
      ["2710", 25_000, null],
      ["1920", -125_000, null],
    ],
  );
});

test("income credits revenue and output VAT, and a supplier stays on the money line", () => {
  const lines = wizardLines({ income: true, grossOre: 11_500, vatCode: "31", account: "3000", moneyAccount: "1900" });
  assert.deepEqual(
    lines.map((l) => [l.account, l.amount_ore]),
    [
      ["3000", -10_000],
      ["2700", -1_500],
      ["1900", 11_500],
    ],
  );
  const owed = wizardLines({ grossOre: 500, vatCode: "", account: "7500", moneyAccount: "2400", partyNo: "20001" });
  assert.deepEqual(owed.map((l) => l.party_no), [null, "20001"]);
});

test("a code without a rate keeps the code and splits nothing", () => {
  const lines = wizardLines({ income: true, grossOre: 9_900, vatCode: "5", account: "3100", moneyAccount: "1920" });
  assert.deepEqual(
    lines.map((l) => [l.account, l.amount_ore, l.vat_code]),
    [
      ["3100", -9_900, "5"],
      ["1920", 9_900, null],
    ],
  );
});

test("a lasting purchase at the limit is an asset, below it a cost", () => {
  const it = { konto: "6350", anleggskonto: "1280" };
  assert.equal(purchaseAccount(it, 3_000_000, true, 3_000_000), "1280");
  assert.equal(purchaseAccount(it, 2_999_999, true, 3_000_000), "6350");
  assert.equal(purchaseAccount(it, 5_000_000, false, 3_000_000), "6350");
  assert.equal(purchaseAccount({ konto: "6995", anleggskonto: null }, 5_000_000, true, 3_000_000), "6995");
});
