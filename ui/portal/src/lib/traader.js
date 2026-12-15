// Tråder på bilag, faktura og utlegg (#96, docs/meldinger.md §10): antall
// meldinger per anker, til merket i listene. Et liste uten merker er
// bedre enn en liste som ikke vises, så en feil gir et tomt kart.
import { api } from "./api.js";

export async function threadCounts(companyId, kind) {
  try {
    const r = await api("/companies/" + companyId + "/threads/" + kind);
    return new Map((r?.traader ?? []).map((t) => [t.anchor_id, t]));
  } catch {
    return new Map();
  }
}

// Hvor et anker bor i portalen, for bjella.
const SECTION = { inbox: "bilag", voucher: "hovedbok", invoice: "faktura", expense: "utlegg" };
export const anchorHref = (v) => "#/c/" + v.company_id + "/" + SECTION[v.anker] + "/" + v.anchor_id;
