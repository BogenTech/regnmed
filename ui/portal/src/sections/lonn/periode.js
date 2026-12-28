// Which month the payroll form offers, and how a payslip file is named.

// The month after the latest run — payroll is run month by month, so that
// is the next one due. With no run yet, the current month. A form that
// opened on «januar» in November was one click from booking the wrong
// month. A month whose run was reversed is owed a new one, so it goes first.
export function nextPeriod(runs, todayIso) {
  const waiting = waitingRun(runs);
  if (waiting) return { year: waiting.ar, month: waiting.maned };
  const latest = latestRun(runs.filter((k) => !k.tilbakefort));
  if (!latest) return { year: Number(todayIso.slice(0, 4)), month: Number(todayIso.slice(5, 7)) };
  return latest.maned === 12
    ? { year: latest.ar + 1, month: 1 }
    : { year: latest.ar, month: latest.maned + 1 };
}

// The latest reversed run that no run has taken over for.
export function waitingRun(runs) {
  const replaced = new Set(runs.map((k) => k.erstatter_kjoring));
  return latestRun(runs.filter((k) => k.tilbakefort && !replaced.has(k.id)));
}

function latestRun(runs) {
  return runs.reduce(
    (best, k) => (!best || k.ar * 12 + k.maned > best.ar * 12 + best.maned ? k : best),
    null,
  );
}

// The latest run's zone, or none: a guessed zone on a first run would post
// the wrong employer contribution to an append-only ledger. A reversed run
// says nothing: its zone may be what was wrong.
export function startingZone(runs) {
  return latestRun(runs.filter((k) => !k.tilbakefort))?.sone ?? "";
}

// Whether the form treats someone as gone in `month` (YYYY-MM). A month run
// again is run as it was: whoever has left since was still employed then.
export function hasLeft(endIso, month, todayIso, undone) {
  if (!endIso) return false;
  return endIso < month + "-01" || (endIso < todayIso && !undone);
}

// Who starts ticked: everyone in the undone run when a month is run again,
// otherwise everyone who has not left.
export function startsTicked(employeeId, left, undone) {
  return undone ? undone.ansatte.some((a) => a.employee_id === employeeId) : !left;
}

// Whether this is the last monthly payday before the employee leaves, when
// all holiday pay falls due (ferieloven § 11 nr. 3). The server's own rule,
// next_monthly_payday in regnmed-core: a payday on the last of a month
// stays on the last.
export function leavesBeforeNextPayday(endIso, paidIso) {
  if (!endIso || !paidIso) return false;
  const [y, m, d] = paidIso.split("-").map(Number);
  const lastOf = (month) => new Date(Date.UTC(y, month, 0)).getUTCDate();
  const day = d === lastOf(m) ? lastOf(m + 1) : Math.min(d, lastOf(m + 1));
  return endIso < new Date(Date.UTC(y, m, day)).toISOString().slice(0, 10);
}

function slugOf(name) {
  return name
    .toLowerCase()
    .replace(/æ/g, "ae")
    .replace(/ø/g, "o")
    .replace(/å/g, "a")
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "")
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-|-$/g, "");
}

// «lonnsslipp-2026-06-kari-utvikler.pdf»: one file per person and month,
// so a folder of them can be told apart.
export function slipFilename(year, month, name) {
  return `lonnsslipp-${year}-${String(month).padStart(2, "0")}-${slugOf(name)}.pdf`;
}

// «sammenstilling-2026-kari-utvikler.pdf»: one person's pay for a year,
// so two of them must never share a name.
export function statementFilename(year, name) {
  return `sammenstilling-${year}-${slugOf(name)}.pdf`;
}
