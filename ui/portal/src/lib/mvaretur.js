// Coming back from ID-porten after approving a filing. The answer is kept
// until the filing's page can post it with the person's own token, so it
// survives a login in between. The company and filing ride in `state`, and
// a fourth part names the form when it is not the mva-melding: both come
// back through the one redirect registered at ID-porten.

const KEY = "regnmed-mva-retur";
const TERM = "regnmed-mva-termin";

export function lesRetur(search) {
  const q = new URLSearchParams(search);
  const state = q.get("state") ?? "";
  const [companyId, filingId, nonce, kind = "mva"] = state.split(".");
  if (!companyId || !filingId || !nonce) return null;
  const code = q.get("code");
  const error = q.get("error");
  if (!code && !error) return null;
  return { companyId, filingId, state, code, error, kind };
}

// The address to land on, with the term the person was looking at.
const PAGES = { arsregnskap: "/rapporter/arsregnskap", skattemelding: "/rapporter/skattemelding" };

export function returAdresse(retur, termin) {
  const page = PAGES[retur.kind] ?? "/mva";
  return "#/c/" + encodeURIComponent(retur.companyId) + page + (termin ? "?" + termin : "");
}

export function husk(retur) {
  sessionStorage.setItem(KEY, JSON.stringify(retur));
}

export function huskTermin(year, termin) {
  const where = termin === undefined ? { year } : { year, termin };
  sessionStorage.setItem(TERM, new URLSearchParams(where).toString());
}

export function tattTermin() {
  const value = sessionStorage.getItem(TERM);
  sessionStorage.removeItem(TERM);
  return value;
}

export const harRetur = () => sessionStorage.getItem(KEY) !== null;

// Handed out once, to the page of its own form: a code that is posted
// twice would only be refused.
export function taRetur(companyId, kind = "mva") {
  let retur = null;
  try {
    retur = JSON.parse(sessionStorage.getItem(KEY));
  } catch {
    sessionStorage.removeItem(KEY);
  }
  if (retur?.companyId !== companyId || (retur.kind ?? "mva") !== kind) return null;
  sessionStorage.removeItem(KEY);
  return retur;
}
