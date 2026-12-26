// /me-svaret: «selskapene jeg kan opptre for, og som hva». Lastes én
// gang per økt og deles av skallet og seksjonene; reload() etter
// endringer som gir nye tilganger (onboarding, oppdrag).

import { api } from "./api.js";

export const me = $state({
  loaded: false,
  personId: null,
  name: "",
  email: "",
  companies: [],
  nyeTilganger: 0,
  // Byråer som vil føre regnskapet for et selskap (#419 F1) — venter på
  // at brukeren godtar eller avslår; løses aldri inn av seg selv.
  klientinvitasjoner: [],
  // Aktiv plattformrolle (docs/auth.md §8): {rolle, valid_to} eller null.
  // Gir INGEN selskabstilgang — bare Plattform-visningen i menyen.
  plattform: null,
  // Selskaper jeg er inne i som BogenTech støtte akkurat nå. Ikke mine
  // selskaper, så de står ikke i listen over dem.
  support: [],
});

export async function loadMe(force = false) {
  if (me.loaded && !force) return;
  const svar = await api("/me");
  me.personId = svar.person_id || null;
  me.name = svar.name || "";
  me.email = svar.email || "";
  me.companies = svar.companies || [];
  me.plattform = svar.plattform || null;
  me.support = (svar.support_access || []).map((s) => ({ ...s, access: "support" }));
  me.klientinvitasjoner = svar.klientinvitasjoner || [];
  // Invitations redeemed by this very call — the invited user's first
  // login should say so instead of silently listing the companies.
  me.nyeTilganger = svar.nye_tilganger || 0;
  me.loaded = true;
}

export function company(companyId) {
  const her = (c) => c.company_id === companyId;
  return me.companies.find(her) || me.support.find(her) || null;
}

// Rettighetene fra /me — BARE visning: seksjonene skjuler knapper som
// ville fått 403, serveren nekter uansett (docs/auth.md). Mangler
// listen (gammelt svar), vises ingenting skrivbart — fail-closed.
export function harRett(companyId, rett) {
  const c = company(companyId);
  return !!c && Array.isArray(c.rettigheter) && c.rettigheter.includes(rett);
}

// A sole proprietor (enkeltpersonforetak): private withdrawals instead of
// salary, and no tax cost of its own (docs/enk.md).
export function isEnk(companyId) {
  return company(companyId)?.orgform === "ENK";
}
