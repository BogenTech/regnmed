// Pure helpers for the Oppdrag section: what a firm and an engagement are
// called, and the search over the directory of verified firms.

// The firm's kind decides the oppdrag's kind (regnmed-db::request_engagement).
export const BYRATYPE = { regnskap: "Regnskapsfører", revisjon: "Revisor" };

export const VIS_MAKS = 20;

// What an oppdrag covers (#419): the role the firm's people get. The
// built-in scopes a regnskap oppdrag may carry, widest first — the same
// list the API accepts (regnmed-api::engagement::ENGAGEMENT_ROLES).
// A revisjon is always «revisor» and offers no choice.
export const OMFANG = [
  { role: "bokforing", navn: "Regnskapsføring", hjelp: "Den daglige økonomien, også lønn" },
  { role: "lonn", navn: "Bare lønn", hjelp: "Lønn og a-melding, lesing av resten" },
  { role: "les", navn: "Lesetilgang", hjelp: "Ser regnskapet, endrer ingenting" },
];

// The scope as a person reads it; a company's own role by its name.
export function omfangNavn(role) {
  if (role === "revisor") return "Revisjon";
  return OMFANG.find((o) => o.role === role)?.navn ?? "Egen rolle «" + role + "»";
}

// What the firm will do, for the invitation the client answers.
export function tjeneste(role) {
  return (
    { revisor: "revidere regnskapet", lonn: "kjøre lønnen", les: "følge regnskapet" }[role] ||
    "føre regnskapet"
  );
}

// Name (any case, any part) or orgnr (spaces ignored). Returns every
// match; the caller shows the first VIS_MAKS and says how many there are.
export function finnByraer(firms, sok, type = "") {
  const q = sok.trim().toLowerCase();
  const sifre = q.replace(/\s/g, "");
  return firms.filter(
    (f) =>
      (!type || f.kind === type) &&
      (!q ||
        f.name.toLowerCase().includes(q) ||
        (/^\d+$/.test(sifre) && f.orgnr.includes(sifre))),
  );
}

// "123456789" → "123 456 789", how Brønnøysund prints it.
export function formatOrgnr(n) {
  return /^\d{9}$/.test(n)
    ? n.slice(0, 3) + " " + n.slice(3, 6) + " " + n.slice(6)
    : n;
}
