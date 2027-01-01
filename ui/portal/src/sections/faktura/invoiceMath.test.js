import { test } from "node:test";
import assert from "node:assert/strict";
import { lineNetOre, vatOfBase, milliHours, discountOre, parseDiscountBp, discountText, creditNoteText } from "./invoiceMath.js";

// The same cases regnmed-core rounds; a drift here shows the user a sum
// the issued invoice will not have.
test("line amounts round half away from zero like regnmed-core", () => {
  assert.equal(lineNetOre(2500, 400000), 1000000); // 2,5 × 4 000 kr
  assert.equal(lineNetOre(1500, 1), 2); // 1,5 øre -> 2
  assert.equal(lineNetOre(-1500, 1), -2);
  assert.equal(lineNetOre(333, 100), 33); // 33,3 -> 33
});

test("vat rounds half away from zero in basis points", () => {
  assert.equal(vatOfBase(1000000, 2500), 250000);
  assert.equal(vatOfBase(2, 2500), 1); // 0,5 -> 1
  assert.equal(vatOfBase(-2, 2500), -1);
  assert.equal(vatOfBase(1, 1500), 0); // 0,15 -> 0
});

test("minutes become thousandths of an hour with the server's rounding", () => {
  assert.equal(milliHours(60), 1000);
  assert.equal(milliHours(1), 17); // 16,67 -> 17
  assert.equal(milliHours(450), 7500);
});

// regnmed-core::invoice::discount_ore (#94): same rounding as the VAT.
test("a line discount rounds like regnmed-core and parses as typed", () => {
  assert.equal(discountOre(1000000, 1250), 125000);
  assert.equal(discountOre(105, 5000), 53); // 52,5 -> 53
  assert.equal(discountOre(-105, 5000), -53); // credit note
  assert.equal(parseDiscountBp("12,5"), 1250);
  assert.equal(parseDiscountBp("10 %"), 1000);
  assert.equal(parseDiscountBp(""), 0);
  assert.equal(parseDiscountBp("101"), null);
  assert.equal(parseDiscountBp("-1"), null);
  assert.equal(parseDiscountBp("x"), null);
  assert.equal(discountText(1250), "12,5");
  assert.equal(discountText(0), "");
});

// Crediting a paid invoice settles nothing: the customer has money coming.
test("a credit note says what the customer has coming", () => {
  assert.match(creditNoteText({ remaining_ore: 0 }), /gjort opp/);
  assert.match(creditNoteText({ remaining_ore: -1450000 }), /Kunden har 14.500,00 kr til gode/);
  assert.match(
    creditNoteText({ remaining_ore: -115000, valuta: "CHF", remaining_valuta_cent: -10000 }),
    /Kunden har 100,00 CHF til gode/,
  );
});
