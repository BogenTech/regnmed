// Seksjonsmenyen — én liste, brukt av skallet og ruteren.

// Ordered by workflow, roughly daily → periodic: salgsflyten øverst
// (faktura → kunder → produkter → prosjekter → timer), så dokumenter
// inn (bilag, utlegg), penger (bank, reskontro), regnskapet
// (hovedbok, mva, rapporter), det periodiske (lønn, anlegg,
// aksjonærer) — og Administrasjon sist, som konvensjonen er.
export const SEKSJONER = [
  ["oversikt", "Oversikt"],
  // Meldinger rett under Oversikt: det er der man spør en kollega,
  // regnskapsføreren eller en agent, og det skal ikke måtte letes etter.
  ["meldinger", "Meldinger"],
  ["faktura", "Faktura"], ["kunder", "Kunder"], ["produkter", "Produkter"],
  ["prosjekter", "Prosjekter"], ["timer", "Timer"],
  ["leverandorer", "Leverandører"], ["bilag", "Bilag"], ["utlegg", "Utlegg"],
  ["bank", "Bank"], ["reskontro", "Reskontro"],
  ["hovedbok", "Hovedbok"], ["mva", "Mva"], ["rapporter", "Rapporter"],
  ["lonn", "Lønn"], ["anlegg", "Anlegg"], ["aksjonarer", "Aksjonærer"],
  ["admin", "Administrasjon"],
];

// Brukere, Oppdrag og Periode gikk inn i Administrasjon-konsollen som
// faner. Adressene består (gamle bokmerker og lenker virker — App.svelte
// ruter dem fortsatt), de står bare ikke i menyen lenger.
export const FLYTTET_TIL_ADMIN = { brukere: "brukere", oppdrag: "oppdrag", periode: "periode" };

// Det en ansatt får se (#54). Portalen SKJULER bare — serveren nekter,
// og det er der sannheten ligger. Menyen finnes for at man ikke skal
// klikke seg inn i en feilmelding, ikke som en sperre. Prosjekter er
// med: registeret er lesbart for ansatte (DIMENSJON_LES i
// ansattbunten — det må finnes noe å føre timene på), skriveknappene
// styres av DIMENSJON_SKRIV inne i seksjonen. Lønn er med for
// sammenstillingen (LONNSSLIPP_LES_EGEN): seksjonen viser da bare den.
export const ANSATT_MENY = ["meldinger", "prosjekter", "timer", "utlegg", "bilag", "lonn"];

export function seksjonNavn(slug) {
  const hit = SEKSJONER.find(([s]) => s === slug);
  return hit ? hit[1] : slug;
}
