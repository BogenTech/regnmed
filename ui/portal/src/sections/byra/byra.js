// Pure helpers for the Byrå view, tested in byra.test.js.

import { samtykkevarsel } from "../../lib/bankkobling.js";

// What an engagement covers, in words a user reads (#419).
export { omfangNavn } from "../oppdrag/byra.js";

// Active clients first (they are what the page is for), each list sorted
// by name; ended engagements are history and listed apart. `valid_to` is
// exclusive: an engagement that ends today has already ended.
export function delKlienter(clients, idag) {
  const etterNavn = (a, b) => a.company.localeCompare(b.company, "nb");
  const aktiv = (e) => !e.valid_to || e.valid_to > idag;
  return {
    aktive: clients.filter(aktiv).sort(etterNavn),
    avsluttede: clients.filter((e) => !aktiv(e)).sort(etterNavn),
  };
}

const flertall = (n, en, flere) => n + " " + (n === 1 ? en : flere);
const dagerTil = (iso, idag) => Math.round((Date.parse(iso + "T00:00") - Date.parse(idag + "T00:00")) / 864e5);

// What waits in one client, as lines that link to where it is done
// (#419 F17). A null figure is one the caller may not see in that client
// and is left out — never shown as zero. `kr` formats whole kroner.
export function arbeid(w, idag, kr) {
  if (!w) return [];
  const linjer = [];
  if (w.next_deadline) {
    const d = w.next_deadline;
    const dager = dagerTil(d.date, idag);
    linjer.push({
      til: "mva",
      tekst: d.sent ? "Mva " + d.label.toLowerCase() + " sendt, venter på svar" : "Mva " + d.label.toLowerCase(),
      detalj: d.sent ? "" : "frist " + (dager === 0 ? "i dag" : "om " + flertall(dager, "dag", "dager")),
      haster: !d.sent && dager <= 7,
    });
  }
  if (w.overdue_count) {
    linjer.push({
      til: "faktura?status=overdue",
      tekst: flertall(w.overdue_count, "forfalt faktura", "forfalte fakturaer"),
      detalj: kr(w.overdue_ore) + " kr",
      haster: true,
    });
  }
  const samtykke = w.bank_consent_until
    ? samtykkevarsel({ status: "aktiv", gyldig_til: w.bank_consent_until }, idag)
    : null;
  if (samtykke) linjer.push({ til: "bank", tekst: "Forny samtykket til banken", ...samtykke });
  if (w.inbox_waiting) {
    linjer.push({ til: "bilag", tekst: flertall(w.inbox_waiting, "bilag i innboksen", "bilag i innboksen") });
  }
  if (w.bank_unmatched) {
    linjer.push({ til: "bank", tekst: flertall(w.bank_unmatched, "bankpost å avstemme", "bankposter å avstemme") });
  }
  return linjer;
}

// The work queue's order: the nearest unsent mva deadline first, then the
// client with the most waiting, then the name. Clients without figures
// (not loaded, or no access) sink to the bottom in name order.
export function etterArbeid(klienter, arbeidPer) {
  const frist = (e) => {
    const d = arbeidPer[e.company_id]?.next_deadline;
    return d && !d.sent ? d.date : "9999-12-31";
  };
  const mengde = (e) => {
    const w = arbeidPer[e.company_id] || {};
    return (w.overdue_count || 0) + (w.inbox_waiting || 0) + (w.bank_unmatched || 0);
  };
  return [...klienter].sort(
    (a, b) =>
      frist(a).localeCompare(frist(b)) || mengde(b) - mengde(a) || a.company.localeCompare(b.company, "nb"),
  );
}

// Which clients a member works with (migration 0160). `klienter` is null
// for all of them; an admin always reaches all, whatever is stored.
export const alleKlienter = (m) => m.rolle === "admin" || !m.klienter;
export const naarKlient = (m, companyId) => alleKlienter(m) || m.klienter.includes(companyId);

// `aktive` are the firm's active clients: an ended one still in a
// member's list is not counted, since it gives nothing.
export function klientOmfang(m, aktive) {
  if (alleKlienter(m)) return "Alle klienter";
  const antall = aktive.filter((e) => m.klienter.includes(e.company_id)).length;
  return antall ? antall + " av " + aktive.length + " klienter" : "Ingen klienter";
}
