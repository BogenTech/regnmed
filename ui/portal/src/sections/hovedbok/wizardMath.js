// The lines the purchase and income wizard posts (#98), tested in
// wizardMath.test.js. The kinds and their accounts come from the server
// (regnmed-core::voucher_kinds); this only turns an answer into lines.
import { INPUT_VAT, splitGross } from "../bilag/bookingMath.js";
import { VAT } from "./voucherMath.js";

// The VAT choices offered, as [code, label]: purchases deduct, income charges.
export const PURCHASE_VAT = Object.entries(INPUT_VAT).map(([code, v]) => [code, v.label]);
export const INCOME_VAT = [
  ["3", "25 %"],
  ["31", "15 %"],
  ["33", "12 %"],
  ["5", "0 %, fritatt"],
  ["6", "Utenfor mva-loven"],
  ["", "Uten mva"],
];

// The account a purchase goes to: the kind's asset account when the
// user says it lasts three years or more AND it costs at least the
// aktiveringsgrense excluding VAT (sktl. §14-40), otherwise its cost
// account.
export function purchaseAccount(kind, netOre, lasting, limitOre) {
  return kind.anleggskonto && lasting && limitOre != null && netOre >= limitOre ? kind.anleggskonto : kind.konto;
}

// Gross in øre to lines: the net on `account` with the VAT code, the
// VAT on 2710/2700, and the gross on `moneyAccount` (with the party when
// one is given). A purchase debits the account, income credits it.
// Codes without a rate (5, 6) stay on the line with no VAT split out.
export function wizardLines({ income, grossOre, vatCode, account, moneyAccount, partyNo }) {
  const sign = income ? -1 : 1;
  const vat = VAT[vatCode];
  const { base, vat: vatOre } = splitGross(grossOre, vat?.bp ?? 0);
  const lines = [{ account, amount_ore: sign * base, vat_code: vatCode || null, party_no: null }];
  if (vatOre) lines.push({ account: vat.account, amount_ore: sign * vatOre, vat_code: null, party_no: null });
  lines.push({ account: moneyAccount, amount_ore: -sign * grossOre, vat_code: null, party_no: partyNo || null });
  return lines;
}
