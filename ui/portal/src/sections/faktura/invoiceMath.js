// The invoice arithmetic of regnmed-core, mirrored so the new-invoice
// form can show the exact sum while the user types. The server stays
// authoritative: it recomputes on issue with the rate valid on the
// invoice date. Rates here are today's (the same table VatSelect shows).

import { kr } from "../../lib/format.js";

export const VAT_CODES = {
  3: { bp: 2500, label: "25 %" },
  31: { bp: 1500, label: "15 %" },
  33: { bp: 1200, label: "12 %" },
  5: { bp: 0, label: "0 % (fritatt)" },
  6: { bp: 0, label: "Utenfor mva" },
  7: { bp: 0, label: "Uten mva (ikke registrert)" },
};

const roundHalfAway = (numerator, denominator) =>
  Math.sign(numerator) * Math.floor((Math.abs(numerator) + denominator / 2) / denominator);

// regnmed-core::invoice::line_net_ore: quantity in thousandths × øre.
export function lineNetOre(quantityMilli, unitPriceOre) {
  return roundHalfAway(quantityMilli * unitPriceOre, 1000);
}

// regnmed-core::vat::vat_of_base: basis points, half away from zero.
export function vatOfBase(baseOre, rateBp) {
  return roundHalfAway(baseOre * rateBp, 10000);
}

// regnmed-core::invoice::discount_ore (#94): the same rounding as VAT.
export function discountOre(amountOre, discountBp) {
  return vatOfBase(amountOre, discountBp);
}

// A discount as typed ("10", "12,5", "") to basis points; null when it is
// not a number from 0 to 100.
export function parseDiscountBp(text) {
  const t = String(text ?? "").replace(/[\s%]/g, "").replace(",", ".");
  if (!t) return 0;
  const percent = Number(t);
  if (!isFinite(percent) || percent < 0 || percent > 100) return null;
  return Math.round(percent * 100);
}

// Basis points back to what the field shows: 1250 → "12,5", 0 → "".
export const discountText = (bp) => (bp ? (bp / 100).toLocaleString("nb-NO") : "");

// regnmed-db::timesheet::milli_hours: minutes to thousandths of an hour.
export function milliHours(minutes) {
  return Math.floor((minutes * 1000 + 30) / 60);
}

// What a credit note leaves behind. Its remainder is negative while the
// customer has money coming: the invoice was paid, in full or in part.
export function creditNoteText(note) {
  if (!note.remaining_ore) return "Kreditnotaen er gjort opp. Ingenting gjenstår.";
  const owed = note.valuta
    ? kr(Math.abs(note.remaining_valuta_cent)) + " " + note.valuta
    : kr(Math.abs(note.remaining_ore)) + " kr";
  return "Kunden har " + owed + " til gode. Betal det tilbake, eller trekk det fra en annen faktura.";
}
