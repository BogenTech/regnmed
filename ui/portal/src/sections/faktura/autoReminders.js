// Automatic reminders (#68): how the due list is split and linked.

export const STEP_LABEL = {
  paminnelse: "Betalingspåminnelse",
  purring: "Purring",
  inkassovarsel: "Inkassovarsel",
  rentekrav: "Krav om forsinkelsesrente",
};

/** Ready = the next run sends it; paused = a human took it out. */
export function splitDue(due) {
  const paused = (d) => d.holds.some((h) => h.reason === "paused");
  return {
    ready: due.filter((d) => !d.holds.length),
    waiting: due.filter((d) => d.holds.length && !paused(d)),
    paused: due.filter(paused),
  };
}

// What must be looked at on the invoice before a new step makes sense.
const FIX_FIRST = [
  "invoice_not_sent",
  "previous_not_sent",
  "unmatched_payment",
  "foreign_currency",
  "small_amount",
  "paused",
];

/** The invoice, with the reminder form open on this step when that is the
 *  next thing to do. */
export function reviewHref(companyId, d) {
  const open = !d.holds.some((h) => FIX_FIRST.includes(h.reason));
  return "#/c/" + companyId + "/faktura/" + d.invoice_id + (open && d.holds.length ? "?purring=" + d.steg : "");
}
