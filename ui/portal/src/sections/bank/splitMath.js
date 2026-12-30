// One bank line on several accounts, tested in splitMath.test.js. Amounts
// follow the bank line's own direction: for money in, 1000 is a sale and
// −30 a fee the provider kept; for money out, 300 and 200 make up 500.
import { oreOrNull } from "../../lib/format.js";

// Each row's amount in øre, null where the text is not an amount. A row with
// amount null has not been typed in and takes what the others leave.
export function rowAmounts(rows, totalOre) {
  const typed = rows.map((r) => (r.amount === null ? null : oreOrNull(r.amount)));
  const rest = totalOre - typed.reduce((sum, v) => sum + (v ?? 0), 0);
  return rows.map((r, i) => (r.amount === null ? rest : typed[i]));
}

// The amount row i gets when an invoice with openOre outstanding is picked on
// it. null: leave the row taking the rest, which is a payment of all or part
// of that invoice.
export function invoiceAmount(rows, i, totalOre, openOre) {
  return rows[i].amount === null && rowAmounts(rows, totalOre)[i] <= openOre ? null : openOre;
}

// What is left to place: 0 when the rows add up to the bank line.
export function leftToPlace(rows, totalOre) {
  return totalOre - rowAmounts(rows, totalOre).reduce((sum, v) => sum + (v ?? 0), 0);
}
