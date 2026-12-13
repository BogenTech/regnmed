// Pure helpers for the private withdrawal form, tested in
// privateMath.test.js. The server decides; these only shape the question.

// The rates a withdrawal can carry. Outside the VAT Act (code 6) is the
// «Nei» answer, not a rate.
export const WITHDRAWAL_VAT = [
  ["3", "25 %"],
  ["31", "15 %"],
  ["33", "12 %"],
  ["5", "0 %, fritatt (f.eks. bøker)"],
];

// Was the company VAT registered on `date`? history: the registrations
// from /settings, in any order. No row before the date means no.
export function registeredOn(history, date) {
  const row = (history || [])
    .filter((h) => h.valid_from <= date)
    .reduce((a, b) => (!a || b.valid_from > a.valid_from ? b : a), null);
  return row?.mva_registrert === true;
}

// The code to send: null when there is nothing to ask, undefined while
// the question is unanswered.
export function vatCode({ inKind, registered, taxable, rate }) {
  if (!inKind || !registered) return null;
  if (taxable === "ja") return rate;
  return taxable === "nei" ? "6" : undefined;
}
