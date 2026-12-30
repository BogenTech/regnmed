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

// The rows a provider's payout report gives: what was sold less refunds, the
// fee, and what is neither. Only the fee's account is known.
export function reportRows(report) {
  return [
    { ore: report.sales_ore + report.refunds_ore, fee: false },
    { ore: report.fees_ore, fee: true },
    { ore: report.other_ore, fee: false },
  ].filter((r) => r.ore !== 0);
}

// Whether sales on `day` can belong to another VAT period (two months) or
// year than the day the money arrived.
const period = (day) => day.slice(0, 5) + Math.ceil(Number(day.slice(5, 7)) / 2);
export const otherPeriod = (day, bookingDate) => !!day && period(day) !== period(bookingDate);

const words = (s) => " " + (s || "").toUpperCase().replace(/[^\p{L}\p{N}]+/gu, " ").trim() + " ";

// The one set of invoices whose open amounts add up to totalOre. null when
// none does, and when several do: then only a person can tell.
// shortcut: at most 12 invoices are tried (4096 sets); past that no answer.
function onlySet(invoices, totalOre) {
  if (invoices.length > 12) return null;
  const hits = [];
  const walk = (i, left, picked) => {
    if (left === 0) hits.push(picked);
    if (left <= 0 || hits.length > 1) return;
    for (let j = i; j < invoices.length; j++) walk(j + 1, left - invoices[j].remaining_ore, [...picked, invoices[j]]);
  };
  walk(0, totalOre, []);
  return hits.length === 1 ? hits[0] : null;
}

// The invoices a payment most likely covers, [] when the bank line does not
// say. The line must name them, by invoice number or KID or else by the
// customer, AND exactly one set of them must add up to the whole payment. An
// amount alone is never enough. A suggestion: a person posts it.
export function suggestInvoices(invoices, line) {
  const text = words(line.description + " " + (line.reference || ""));
  const named = (s) => s.trim() !== "" && text.includes(s);
  const numbered = invoices.filter((f) => named(words(String(f.invoice_no))) || named(words(f.kid)));
  // A line that names invoice 101 is never read as paying another one.
  if (numbered.length) return onlySet(numbered, line.amount_ore) ?? [];
  const own = invoices.filter((f) => named(words(f.party_name).replace(/ (AS|ASA|ANS|DA|ENK|KS|NUF|SA) $/, " ")));
  const oneCustomer = new Set(own.map((f) => f.party_no)).size === 1;
  return (oneCustomer && onlySet(own, line.amount_ore)) || [];
}
