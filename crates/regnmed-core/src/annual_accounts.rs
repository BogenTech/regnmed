//! Årsregnskap til Regnskapsregisteret (rskl. §§ 8-1, 8-2; #12,
//! docs/aarsregnskap.md): Brønnøysundregistrenes skjema RR-0002 «vanlig»,
//! the Altinn 3 app `brg/aarsregnskap-vanlig-202406`.
//!
//! Two XML documents in Altinn's orid dialect: the hovedskjema (who, which
//! year, which rules, when the board adopted it) and the underskjema (the
//! figures). Brreg does not publish the XSDs; the tests validate against
//! the JSON Schemas the live app serves, which Altinn Studio generated
//! from them (vendored in docs/aarsregnskap/).
//!
//! The figures come from the ledger only. Each NS 4102 account range maps
//! to exactly one line of the oppstillingsplan; an account outside every
//! range is an obstacle, never silently dropped (bokføringsloven § 4
//! nr. 2). Amounts are whole kroner (`valoer` H): each line is rounded
//! once and every sum is the sum of its rounded lines, so the form adds
//! up. Rounding can leave eiendeler and egenkapital + gjeld a few kroner
//! apart; that difference goes to annen egenkapital and is reported.

use std::collections::BTreeMap;

use chrono::NaiveDate;

use crate::statements::{BalanceLine, Dividends, class_of, is_allocation};
use crate::xml::{Xml, escape};

/// One line of the underskjema: our key, its path under
/// `Skjemainnhold-RR0002U`, the orids of `aarets` and `fjoraarets`, and
/// the label the form uses. Listed in READING order; the renderer moves
/// the few totals the schema puts first in their group (`TOTALS_FIRST`).
pub struct LineDef {
    pub key: &'static str,
    pub path: &'static str,
    pub orid_this: u32,
    pub orid_last: u32,
    pub label: &'static str,
    pub sum: bool,
}

const fn line(
    key: &'static str,
    path: &'static str,
    orid_this: u32,
    orid_last: u32,
    label: &'static str,
    sum: bool,
) -> LineDef {
    LineDef {
        key,
        path,
        orid_this,
        orid_last,
        label,
        sum,
    }
}

#[rustfmt::skip]
pub const LINES: &[LineDef] = &[
    line("salgsinntekt", "resultatregnskapDriftsresultat/inntekt/salgsinntekt", 1340, 7965, "Salgsinntekt", false),
    line("driftsinntekt", "resultatregnskapDriftsresultat/inntekt/driftsinntekt", 7709, 7966, "Annen driftsinntekt", false),
    line("driftsinntektSum", "resultatregnskapDriftsresultat/inntekt/driftsinntektSum", 72, 6972, "Sum inntekter", true),
    line("varekostnad", "resultatregnskapDriftsresultat/kostnad/varekostnad", 101, 6977, "Varekostnad", false),
    line("loennskostnad", "resultatregnskapDriftsresultat/kostnad/loennskostnad", 81, 6979, "Lønnskostnad", false),
    line("avskrivning", "resultatregnskapDriftsresultat/kostnad/avskrivning", 2139, 10181, "Avskrivning på varige driftsmidler og immaterielle eiendeler", false),
    line("nedskrivning", "resultatregnskapDriftsresultat/kostnad/nedskrivning", 2354, 10180, "Nedskrivning av varige driftsmidler og immaterielle eiendeler", false),
    line("annenDriftskostnad", "resultatregnskapDriftsresultat/kostnad/annenDriftskostnad", 82, 7023, "Annen driftskostnad", false),
    line("sumDriftskostnad", "resultatregnskapDriftsresultat/kostnad/sumDriftskostnad", 17126, 17127, "Sum kostnader", true),
    line("driftsresultat", "resultatregnskapDriftsresultat/driftsresultat", 146, 7026, "Driftsresultat", true),
    line("investeringDatterforetakTilknyttetSelskap", "resultatregnskapFinansinntekt/finansinntekt/investeringDatterforetakTilknyttetSelskap", 27934, 27935, "Inntekt på investering i datterselskap og tilknyttet selskap", false),
    line("andreInvesteringer", "resultatregnskapFinansinntekt/finansinntekt/andreInvesteringer", 27936, 27937, "Inntekt på andre investeringer", false),
    line("renteinntektSammeKonsern", "resultatregnskapFinansinntekt/finansinntekt/renteinntektSammeKonsern", 149, 7029, "Renteinntekt fra foretak i samme konsern", false),
    line("annenRenteinntekt", "resultatregnskapFinansinntekt/finansinntekt/annenRenteinntekt", 150, 7030, "Annen renteinntekt", false),
    line("annenFinansinntekt", "resultatregnskapFinansinntekt/finansinntekt/annenFinansinntekt", 152, 7032, "Annen finansinntekt", false),
    line("verdioekningFinansielleInstrumenter", "resultatregnskapFinansinntekt/finansinntekt/verdioekningFinansielleInstrumenter", 24998, 24999, "Verdiøkning av finansielle instrumenter vurdert til virkelig verdi", false),
    line("sumFinansinntekter", "resultatregnskapFinansinntekt/finansinntekt/sumFinansinntekter", 153, 7993, "Sum finansinntekter", true),
    line("verdireduksjonFinansielleInstrumenter", "resultatregnskapFinansinntekt/finanskostnad/verdireduksjonFinansielleInstrumenter", 25004, 25005, "Verdireduksjon av finansielle instrumenter vurdert til virkelig verdi", false),
    line("nedskrivningFinansielleEiendeler", "resultatregnskapFinansinntekt/finanskostnad/nedskrivningFinansielleEiendeler", 7035, 7036, "Nedskrivning av finansielle eiendeler", false),
    line("rentekostnad", "resultatregnskapFinansinntekt/finanskostnad/rentekostnad", 7037, 7038, "Rentekostnad til foretak i samme konsern", false),
    line("annenRentekostnad", "resultatregnskapFinansinntekt/finanskostnad/annenRentekostnad", 2216, 7039, "Annen rentekostnad", false),
    line("annenFinanskostnad", "resultatregnskapFinansinntekt/finanskostnad/annenFinanskostnad", 156, 7041, "Annen finanskostnad", false),
    line("sumFinanskostnader", "resultatregnskapFinansinntekt/finanskostnad/sumFinanskostnader", 17130, 17131, "Sum finanskostnader", true),
    line("nettoFinans", "resultatregnskapFinansinntekt/nettoFinans", 158, 7999, "Netto finans", true),
    line("resultatFoerSkattekostnad", "resultatregnskapResultat/resultat/resultatFoerSkattekostnad", 167, 7042, "Resultat før skattekostnad", true),
    line("skattekostnad", "resultatregnskapResultat/resultat/skattekostnad", 11835, 11836, "Skattekostnad", false),
    line("aarsresultat", "resultatregnskapResultat/resultat/aarsresultat", 172, 7054, "Årsresultat", true),
    line("overfoeringFond", "resultatregnskapResultat/overfoeringer/overfoeringTilFraFond", 7055, 7056, "Overføringer til/fra fond", false),
    line("ordinaertUtbytte", "resultatregnskapResultat/overfoeringer/utbytte", 6112, 9952, "Ordinært utbytte", false),
    line("tilleggsutbytte", "resultatregnskapResultat/overfoeringer/tilleggsutbytte", 38808, 38809, "Tilleggsutbytte", false),
    line("ekstraordinaertUtbytte", "resultatregnskapResultat/overfoeringer/ekstraordinaertUtbytte", 38811, 38812, "Ekstraordinært utbytte", false),
    line("mottattKonsernbidrag", "resultatregnskapResultat/overfoeringer/konsernbidrag", 6113, 10288, "Konsernbidrag", false),
    line("avgittKonsernbidrag", "resultatregnskapResultat/overfoeringer/avgittKonsernbidrag", 36636, 36637, "Avgitt konsernbidrag", false),
    line("fondsemisjon", "resultatregnskapResultat/overfoeringer/fondsemisjon", 183, 7064, "Fondsemisjon", false),
    line("overfoeringUdekketTap", "resultatregnskapResultat/overfoeringer/udekketTap", 185, 7070, "Udekket tap", false),
    line("overfoeringTilFraAnnenEgenkapital", "resultatregnskapResultat/overfoeringer/overfoeringTilFraAnnenEgenkapital", 7065, 7066, "Overføringer til/fra annen egenkapital", false),
    line("sumOverfoeringerOgDisponeringer", "resultatregnskapResultat/overfoeringer/sumOverfoeringerOgDisponeringer", 7071, 7072, "Sum overføringer og disponeringer", true),
    line("forskningUtvikling", "balanseAnleggsmidlerOmloepsmidler/balanseAnleggsmidler/immaterielleEiendelerVarigeDriftsmidler/immaterielleEiendeler/forskningUtvikling", 7073, 7074, "Forskning og utvikling", false),
    line("konsesjonerPatenterLisenserVaremerkerRettigheter", "balanseAnleggsmidlerOmloepsmidler/balanseAnleggsmidler/immaterielleEiendelerVarigeDriftsmidler/immaterielleEiendeler/konsesjonerPatenterLisenserVaremerkerRettigheter", 205, 7075, "Konsesjoner, patenter, lisenser, varemerker og lignende rettigheter", false),
    line("utsattSkattefordel", "balanseAnleggsmidlerOmloepsmidler/balanseAnleggsmidler/immaterielleEiendelerVarigeDriftsmidler/immaterielleEiendeler/utsattSkattefordel", 202, 7076, "Utsatt skattefordel", false),
    line("goodwill", "balanseAnleggsmidlerOmloepsmidler/balanseAnleggsmidler/immaterielleEiendelerVarigeDriftsmidler/immaterielleEiendeler/goodwill", 206, 7077, "Goodwill", false),
    line("sumImmaterielleEiendeler", "balanseAnleggsmidlerOmloepsmidler/balanseAnleggsmidler/immaterielleEiendelerVarigeDriftsmidler/immaterielleEiendeler/sumImmaterielleEiendeler", 2400, 8006, "Sum immaterielle eiendeler", true),
    line("tomterBygningerAnnenFastEiendom", "balanseAnleggsmidlerOmloepsmidler/balanseAnleggsmidler/immaterielleEiendelerVarigeDriftsmidler/varigeDriftsmidler/tomterBygningerAnnenFastEiendom", 1976, 8007, "Tomter, bygninger og annen fast eiendom", false),
    line("maskinAnlegg", "balanseAnleggsmidlerOmloepsmidler/balanseAnleggsmidler/immaterielleEiendelerVarigeDriftsmidler/varigeDriftsmidler/maskinAnlegg", 1975, 8008, "Maskiner og anlegg", false),
    line("skipRiggFly", "balanseAnleggsmidlerOmloepsmidler/balanseAnleggsmidler/immaterielleEiendelerVarigeDriftsmidler/varigeDriftsmidler/skipRiggFly", 1348, 7084, "Skip, rigger, fly og lignende", false),
    line("driftsloesoereInventarVerktoeyKontormaskin", "balanseAnleggsmidlerOmloepsmidler/balanseAnleggsmidler/immaterielleEiendelerVarigeDriftsmidler/varigeDriftsmidler/driftsloesoereInventarVerktoeyKontormaskin", 7725, 8009, "Driftsløsøre, inventar, verktøy, kontormaskiner og lignende", false),
    line("sumVarigeDriftsmidler", "balanseAnleggsmidlerOmloepsmidler/balanseAnleggsmidler/immaterielleEiendelerVarigeDriftsmidler/varigeDriftsmidler/sumVarigeDriftsmidler", 47, 8010, "Sum varige driftsmidler", true),
    line("investeringDatterselskap", "balanseAnleggsmidlerOmloepsmidler/balanseAnleggsmidler/balanseFinansielleAnleggsmidler/investeringDatterselskap", 9686, 10289, "Investeringer i datterselskap", false),
    line("investeringAnnetForetakSammeKonsern", "balanseAnleggsmidlerOmloepsmidler/balanseAnleggsmidler/balanseFinansielleAnleggsmidler/investeringAnnetForetakSammeKonsern", 7727, 8012, "Investeringer i annet foretak i samme konsern", false),
    line("laanForetakSammeKonsern", "balanseAnleggsmidlerOmloepsmidler/balanseAnleggsmidler/balanseFinansielleAnleggsmidler/laanForetakSammeKonsern", 6500, 7093, "Lån til foretak i samme konsern", false),
    line("investeringTilknyttetSelskap", "balanseAnleggsmidlerOmloepsmidler/balanseAnleggsmidler/balanseFinansielleAnleggsmidler/investeringTilknyttetSelskap", 7726, 8013, "Investeringer i tilknyttet selskap", false),
    line("laanTilknyttetSelskapFelleskontrollertVirksomhet", "balanseAnleggsmidlerOmloepsmidler/balanseAnleggsmidler/balanseFinansielleAnleggsmidler/laanTilknyttetSelskapFelleskontrollertVirksomhet", 7098, 7099, "Lån til tilknyttet selskap og felles kontrollert virksomhet", false),
    line("investeringAksjerAndeler", "balanseAnleggsmidlerOmloepsmidler/balanseAnleggsmidler/balanseFinansielleAnleggsmidler/investeringAksjerAndeler", 7100, 7101, "Investeringer i aksjer og andeler", false),
    line("obligasjon", "balanseAnleggsmidlerOmloepsmidler/balanseAnleggsmidler/balanseFinansielleAnleggsmidler/obligasjon", 27583, 27584, "Obligasjoner", false),
    line("annenFordring", "balanseAnleggsmidlerOmloepsmidler/balanseAnleggsmidler/balanseFinansielleAnleggsmidler/annenFordring", 203, 27585, "Andre fordringer", false),
    line("sumFinansielleAnleggsmidler", "balanseAnleggsmidlerOmloepsmidler/balanseAnleggsmidler/balanseFinansielleAnleggsmidler/sumFinansielleAnleggsmidler", 5267, 8014, "Sum finansielle anleggsmidler", true),
    line("sumAnleggsmidler", "balanseAnleggsmidlerOmloepsmidler/balanseAnleggsmidler/sumAnleggsmidler", 217, 7108, "Sum anleggsmidler", true),
    line("lagerbeholdning", "balanseAnleggsmidlerOmloepsmidler/balanseOmloepsmidler/balanseOmloepsmidlerVarerFordringer/varer/lagerbeholdning", 326, 797, "Lager av varer og annen beholdning", false),
    line("sumVarer", "balanseAnleggsmidlerOmloepsmidler/balanseOmloepsmidler/balanseOmloepsmidlerVarerFordringer/varer/sumVarer", 25012, 25013, "Sum varer", true),
    line("kundefordringer", "balanseAnleggsmidlerOmloepsmidler/balanseOmloepsmidler/balanseOmloepsmidlerVarerFordringer/fordringer/kundefordringer", 116, 6921, "Kundefordringer", false),
    line("andreFordringer", "balanseAnleggsmidlerOmloepsmidler/balanseOmloepsmidler/balanseOmloepsmidlerVarerFordringer/fordringer/andreFordringer", 282, 7112, "Andre fordringer", false),
    line("konsernfordringer", "balanseAnleggsmidlerOmloepsmidler/balanseOmloepsmidler/balanseOmloepsmidlerVarerFordringer/fordringer/konsernfordringer", 7128, 6946, "Fordringer på foretak i samme konsern", false),
    line("kravInnbetalingSelskapskapital", "balanseAnleggsmidlerOmloepsmidler/balanseOmloepsmidler/balanseOmloepsmidlerVarerFordringer/fordringer/kravInnbetalingSelskapskapital", 7113, 7114, "Krav på innbetaling av selskapskapital", false),
    line("sumFordringer", "balanseAnleggsmidlerOmloepsmidler/balanseOmloepsmidler/balanseOmloepsmidlerVarerFordringer/fordringer/sumFordringer", 80, 8015, "Sum fordringer", true),
    line("markedsbaserteAksjer", "balanseAnleggsmidlerOmloepsmidler/balanseOmloepsmidler/balanseOmloepsmidlerInvesteringerBankinnskuddKontanter/investering/markedsbaserteAksjer", 7117, 7118, "Markedsbaserte aksjer", false),
    line("markedsbaserteObligasjoner", "balanseAnleggsmidlerOmloepsmidler/balanseOmloepsmidler/balanseOmloepsmidlerInvesteringerBankinnskuddKontanter/investering/markedsbaserteObligasjoner", 9687, 10291, "Markedsbaserte obligasjoner", false),
    line("andreFinansielleInstrumenter", "balanseAnleggsmidlerOmloepsmidler/balanseOmloepsmidler/balanseOmloepsmidlerInvesteringerBankinnskuddKontanter/investering/andreFinansielleInstrumenter", 6429, 7123, "Andre finansielle instrumenter", false),
    line("sumInvesteringer", "balanseAnleggsmidlerOmloepsmidler/balanseOmloepsmidler/balanseOmloepsmidlerInvesteringerBankinnskuddKontanter/investering/sumInvesteringer", 6601, 8018, "Sum investeringer", true),
    line("bankinnskuddKontanter", "balanseAnleggsmidlerOmloepsmidler/balanseOmloepsmidler/balanseOmloepsmidlerInvesteringerBankinnskuddKontanter/bankinnskuddKontanter/bankinnskuddKontanter", 786, 8019, "Bankinnskudd, kontanter og lignende", false),
    line("sumBankinnskuddKontanter", "balanseAnleggsmidlerOmloepsmidler/balanseOmloepsmidler/balanseOmloepsmidlerInvesteringerBankinnskuddKontanter/bankinnskuddKontanter/sumBankinnskuddKontanter", 29042, 29043, "Sum bankinnskudd, kontanter og lignende", true),
    line("sumOmloepsmidler", "balanseAnleggsmidlerOmloepsmidler/balanseOmloepsmidler/sumOmloepsmidler", 194, 7126, "Sum omløpsmidler", true),
    line("sumEiendeler", "balanseAnleggsmidlerOmloepsmidler/sumEiendeler", 219, 7127, "Sum eiendeler", true),
    line("selskapskapital", "balanseEgenkapitalGjeld/balanseEgenkapitalInnskuttOpptjentEgenkapital/innskuttEgenkapital/selskapskapital", 20488, 20489, "Selskapskapital", false),
    line("egneAksjer", "balanseEgenkapitalGjeld/balanseEgenkapitalInnskuttOpptjentEgenkapital/innskuttEgenkapital/egneAksjer", 7131, 7132, "Egne aksjer", false),
    line("overkursfond", "balanseEgenkapitalGjeld/balanseEgenkapitalInnskuttOpptjentEgenkapital/innskuttEgenkapital/overkursfond", 2585, 7135, "Overkurs", false),
    line("annenInnskuttEgenkapital", "balanseEgenkapitalGjeld/balanseEgenkapitalInnskuttOpptjentEgenkapital/innskuttEgenkapital/annenInnskuttEgenkapital", 17110, 17111, "Annen innskutt egenkapital", false),
    line("sumInnskuttEgenkapital", "balanseEgenkapitalGjeld/balanseEgenkapitalInnskuttOpptjentEgenkapital/innskuttEgenkapital/sumInnskuttEgenkapital", 3730, 9984, "Sum innskutt egenkapital", true),
    line("fond", "balanseEgenkapitalGjeld/balanseEgenkapitalInnskuttOpptjentEgenkapital/opptjentEgenkaiptal/fond", 27579, 27580, "Fond", false),
    line("annenEgenkapital", "balanseEgenkapitalGjeld/balanseEgenkapitalInnskuttOpptjentEgenkapital/opptjentEgenkaiptal/annenEgenkapital", 3274, 7140, "Annen egenkapital", false),
    line("udekketTap", "balanseEgenkapitalGjeld/balanseEgenkapitalInnskuttOpptjentEgenkapital/opptjentEgenkaiptal/udekketTap", 249, 7141, "Udekket tap", false),
    line("sumOpptjentEgenkapital", "balanseEgenkapitalGjeld/balanseEgenkapitalInnskuttOpptjentEgenkapital/opptjentEgenkaiptal/sumOpptjentEgenkapital", 9702, 9985, "Sum opptjent egenkapital", true),
    line("sumEgenkapital", "balanseEgenkapitalGjeld/balanseEgenkapitalInnskuttOpptjentEgenkapital/opptjentEgenkaiptal/sumEgenkapital", 250, 7142, "Sum egenkapital", true),
    line("pensjonsforpliktelse", "balanseEgenkapitalGjeld/balanseGjeldOversikt/balanseGjeldAvsetningerForpliktelserAnnenLangsiktigGjeld/avsetningForpliktelser/pensjonsforpliktelse", 238, 6685, "Pensjonsforpliktelser", false),
    line("utsattSkatt", "balanseEgenkapitalGjeld/balanseGjeldOversikt/balanseGjeldAvsetningerForpliktelserAnnenLangsiktigGjeld/avsetningForpliktelser/utsattSkatt", 237, 7143, "Utsatt skatt", false),
    line("andreAvsetningerForpliktelser", "balanseEgenkapitalGjeld/balanseGjeldOversikt/balanseGjeldAvsetningerForpliktelserAnnenLangsiktigGjeld/avsetningForpliktelser/andreAvsetningerForpliktelser", 7157, 7146, "Andre avsetninger for forpliktelser", false),
    line("sumAvsetningerForpliktelser", "balanseEgenkapitalGjeld/balanseGjeldOversikt/balanseGjeldAvsetningerForpliktelserAnnenLangsiktigGjeld/avsetningForpliktelser/sumAvsetningerForpliktelser", 7231, 7230, "Sum avsetninger for forpliktelser", true),
    line("langsiktigKonvertibleLaan", "balanseEgenkapitalGjeld/balanseGjeldOversikt/balanseGjeldAvsetningerForpliktelserAnnenLangsiktigGjeld/annenLangsiktigGjeld/konvertibleLaan", 7147, 7148, "Konvertible lån", false),
    line("obligasjonslaan", "balanseEgenkapitalGjeld/balanseGjeldOversikt/balanseGjeldAvsetningerForpliktelserAnnenLangsiktigGjeld/annenLangsiktigGjeld/obligasjonslaan", 6091, 7149, "Obligasjonslån", false),
    line("langsiktigGjeldKredittinstitusjoner", "balanseEgenkapitalGjeld/balanseGjeldOversikt/balanseGjeldAvsetningerForpliktelserAnnenLangsiktigGjeld/annenLangsiktigGjeld/gjeldKredittinstitusjoner", 7150, 7151, "Gjeld til kredittinstitusjoner", false),
    line("langsiktigKonserngjeld", "balanseEgenkapitalGjeld/balanseGjeldOversikt/balanseGjeldAvsetningerForpliktelserAnnenLangsiktigGjeld/annenLangsiktigGjeld/langsiktigKonserngjeld", 2256, 7152, "Gjeld til foretak i samme konsern", false),
    line("ansvarligLaanekapital", "balanseEgenkapitalGjeld/balanseGjeldOversikt/balanseGjeldAvsetningerForpliktelserAnnenLangsiktigGjeld/annenLangsiktigGjeld/ansvarligLaanekapital", 243, 9989, "Ansvarlig lånekapital", false),
    line("oevrigLangsiktigGjeld", "balanseEgenkapitalGjeld/balanseGjeldOversikt/balanseGjeldAvsetningerForpliktelserAnnenLangsiktigGjeld/annenLangsiktigGjeld/oevrigLangsiktigGjeld", 242, 7155, "Øvrig langsiktig gjeld", false),
    line("sumAnnenLangsiktigGjeld", "balanseEgenkapitalGjeld/balanseGjeldOversikt/balanseGjeldAvsetningerForpliktelserAnnenLangsiktigGjeld/annenLangsiktigGjeld/sumAnnenLangsiktigGjeld", 25019, 25020, "Sum annen langsiktig gjeld", true),
    line("sumLangsiktigGjeld", "balanseEgenkapitalGjeld/balanseGjeldOversikt/balanseGjeldAvsetningerForpliktelserAnnenLangsiktigGjeld/sumLangsiktigGjeld", 86, 7156, "Sum langsiktig gjeld", true),
    line("kortsiktigKonvertibleLaan", "balanseEgenkapitalGjeld/balanseGjeldOversikt/balanseKortsiktigGjeld/konvertibleLaan", 7158, 7159, "Konvertible lån", false),
    line("sertifikatlaan", "balanseEgenkapitalGjeld/balanseGjeldOversikt/balanseKortsiktigGjeld/sertifikatlaan", 9, 7160, "Sertifikatlån", false),
    line("kortsiktigGjeldKredittinstitusjoner", "balanseEgenkapitalGjeld/balanseGjeldOversikt/balanseKortsiktigGjeld/gjeldKredittinstitusjoner", 10926, 13203, "Gjeld til kredittinstitusjoner", false),
    line("leverandoergjeld", "balanseEgenkapitalGjeld/balanseGjeldOversikt/balanseKortsiktigGjeld/leverandoergjeld", 220, 7162, "Leverandørgjeld", false),
    line("betalbarSkatt", "balanseEgenkapitalGjeld/balanseGjeldOversikt/balanseKortsiktigGjeld/betalbarSkatt", 2483, 10293, "Betalbar skatt", false),
    line("skyldigeOffentligeAvgifter", "balanseEgenkapitalGjeld/balanseGjeldOversikt/balanseKortsiktigGjeld/skyldigeOffentligeAvgifter", 225, 7170, "Skyldige offentlige avgifter", false),
    line("utbytte", "balanseEgenkapitalGjeld/balanseGjeldOversikt/balanseKortsiktigGjeld/utbytte", 235, 7171, "Utbytte", false),
    line("kortsiktigKonserngjeld", "balanseEgenkapitalGjeld/balanseGjeldOversikt/balanseKortsiktigGjeld/kortsiktigKonserngjeld", 2255, 7175, "Gjeld til foretak i samme konsern", false),
    line("annenKortsiktigGjeld", "balanseEgenkapitalGjeld/balanseGjeldOversikt/balanseKortsiktigGjeld/annenKortsiktigGjeld", 236, 7182, "Annen kortsiktig gjeld", false),
    line("sumKortsiktigGjeld", "balanseEgenkapitalGjeld/balanseGjeldOversikt/balanseKortsiktigGjeld/sumKortsiktigGjeld", 85, 7183, "Sum kortsiktig gjeld", true),
    line("sumGjeld", "balanseEgenkapitalGjeld/balanseGjeldOversikt/sumGjeld", 1119, 7184, "Sum gjeld", true),
    line("sumEgenkapitalGjeld", "balanseEgenkapitalGjeld/sumEgenkapitalGjeld", 251, 7185, "Sum egenkapital og gjeld", true),
];

/// The totals the schema puts FIRST in their group (the xs:sequence
/// order), unlike the order a reader expects.
const TOTALS_FIRST: &[&str] = &[
    "driftsresultat",
    "nettoFinans",
    "sumEiendeler",
    "sumAnleggsmidler",
    "sumOmloepsmidler",
    "sumEgenkapitalGjeld",
    "sumGjeld",
    "sumLangsiktigGjeld",
];

/// The schema's required leaves: written even when zero.
const REQUIRED: &[&str] = &["aarsresultat", "sumEiendeler", "sumEgenkapitalGjeld"];

/// NS 4102 account ranges (inclusive, first four digits) → line.
/// Income (class 3, 80xx) is shown negated so it reads positive, like
/// class 2 in the balance; costs and assets as booked.
const RANGES: &[(u32, u32, &str)] = &[
    (1000, 1019, "forskningUtvikling"),
    (
        1020,
        1069,
        "konsesjonerPatenterLisenserVaremerkerRettigheter",
    ),
    (1070, 1079, "utsattSkattefordel"),
    (1080, 1099, "goodwill"),
    (1100, 1199, "tomterBygningerAnnenFastEiendom"),
    (1200, 1219, "maskinAnlegg"),
    (1220, 1229, "skipRiggFly"),
    (1230, 1299, "driftsloesoereInventarVerktoeyKontormaskin"),
    (1300, 1309, "investeringDatterselskap"),
    (1310, 1319, "investeringAnnetForetakSammeKonsern"),
    (1320, 1329, "laanForetakSammeKonsern"),
    (1330, 1339, "investeringTilknyttetSelskap"),
    (
        1340,
        1349,
        "laanTilknyttetSelskapFelleskontrollertVirksomhet",
    ),
    (1350, 1359, "investeringAksjerAndeler"),
    (1360, 1369, "obligasjon"),
    (1370, 1399, "annenFordring"),
    (1400, 1499, "lagerbeholdning"),
    (1500, 1500, "kundefordringer"),
    (1501, 1501, "konsernfordringer"),
    (1502, 1529, "kundefordringer"),
    (1530, 1559, "andreFordringer"),
    (1560, 1564, "konsernfordringer"),
    // 1565 is a receivable on an owner or board member, not on a group company.
    (1565, 1779, "andreFordringer"),
    (1780, 1789, "kravInnbetalingSelskapskapital"),
    (1790, 1799, "andreFordringer"),
    // Skatteetatens 1800 is non-market shares, not group shares.
    (1800, 1809, "andreFinansielleInstrumenter"),
    (1810, 1819, "markedsbaserteAksjer"),
    (1820, 1839, "markedsbaserteObligasjoner"),
    (1840, 1899, "andreFinansielleInstrumenter"),
    (1900, 1999, "bankinnskuddKontanter"),
    (2000, 2009, "selskapskapital"),
    (2010, 2019, "egneAksjer"),
    (2020, 2029, "overkursfond"),
    (2030, 2039, "annenInnskuttEgenkapital"),
    (2040, 2049, "fond"),
    (2050, 2079, "annenEgenkapital"),
    (2080, 2099, "udekketTap"),
    (2100, 2119, "pensjonsforpliktelse"),
    (2120, 2129, "utsattSkatt"),
    // 2130 derivatives and 2160 unearned income are debt, not provisions.
    (2130, 2179, "oevrigLangsiktigGjeld"),
    (2180, 2199, "andreAvsetningerForpliktelser"),
    (2200, 2209, "langsiktigKonvertibleLaan"),
    (2210, 2219, "obligasjonslaan"),
    (2220, 2249, "langsiktigGjeldKredittinstitusjoner"),
    (2250, 2259, "oevrigLangsiktigGjeld"),
    (2260, 2269, "langsiktigKonserngjeld"),
    (2270, 2279, "oevrigLangsiktigGjeld"),
    (2280, 2289, "ansvarligLaanekapital"),
    (2290, 2299, "oevrigLangsiktigGjeld"),
    (2300, 2319, "kortsiktigKonvertibleLaan"),
    (2320, 2349, "annenKortsiktigGjeld"),
    (2350, 2359, "sertifikatlaan"),
    (2360, 2399, "kortsiktigGjeldKredittinstitusjoner"),
    (2400, 2459, "leverandoergjeld"),
    (2460, 2469, "kortsiktigKonserngjeld"),
    (2470, 2499, "annenKortsiktigGjeld"),
    (2500, 2599, "betalbarSkatt"),
    (2600, 2799, "skyldigeOffentligeAvgifter"),
    (2800, 2899, "utbytte"),
    (2900, 2919, "annenKortsiktigGjeld"),
    (2920, 2929, "kortsiktigKonserngjeld"),
    (2930, 2999, "annenKortsiktigGjeld"),
    (3000, 3399, "salgsinntekt"),
    (3400, 3999, "driftsinntekt"),
    (4000, 4999, "varekostnad"),
    (5000, 5999, "loennskostnad"),
    (6000, 6049, "avskrivning"),
    (6050, 6099, "nedskrivning"),
    (6100, 7999, "annenDriftskostnad"),
    (8000, 8029, "investeringDatterforetakTilknyttetSelskap"),
    (8030, 8039, "renteinntektSammeKonsern"),
    (8040, 8053, "annenRenteinntekt"),
    // 8054/8059 are guarantee income, not interest.
    (8054, 8079, "annenFinansinntekt"),
    (8080, 8089, "verdioekningFinansielleInstrumenter"),
    (8090, 8099, "andreInvesteringer"),
    (8100, 8104, "verdireduksjonFinansielleInstrumenter"),
    (8105, 8109, "annenFinanskostnad"),
    (8110, 8119, "nedskrivningFinansielleEiendeler"),
    (8120, 8129, "annenFinanskostnad"),
    (8130, 8139, "rentekostnad"),
    (8140, 8153, "annenRentekostnad"),
    (8154, 8159, "annenFinanskostnad"),
    (8160, 8199, "annenFinanskostnad"),
    (8300, 8399, "skattekostnad"),
];

fn line_for(account: &str) -> Option<&'static str> {
    let n: u32 = account.get(..4)?.parse().ok()?;
    RANGES
        .iter()
        .find(|(from, to, _)| (*from..=*to).contains(&n))
        .map(|r| r.2)
}

/// Øre → whole kroner, half away from zero.
pub(crate) fn kroner(ore: i64) -> i64 {
    (ore + ore.signum() * 50) / 100
}

/// One year's figures in whole kroner, keyed by line, sums included.
#[derive(Debug, Clone, Default)]
pub struct Year {
    pub amounts: BTreeMap<&'static str, i64>,
    /// Kroner added to annen egenkapital so the rounded balance balances.
    pub rounding_kr: i64,
    /// Why this year cannot be filed as it stands (Norwegian, shown).
    pub obstacles: Vec<String>,
}

impl Year {
    pub fn get(&self, key: &str) -> i64 {
        self.amounts.get(key).copied().unwrap_or(0)
    }

    fn sum(&self, keys: &[&str]) -> i64 {
        keys.iter().map(|k| self.get(k)).sum()
    }

    /// `income`: the fiscal year's saldo per account (only classes 3–8
    /// are read); `balance`: every account accumulated through the
    /// balance date (classes 1–2 read, 3–8 checked for an undisposed
    /// result). Both in ledger sign, as `regnmed-db::balance_lines` gives.
    /// `dividends` comes beside them: no account tells the kinds apart.
    pub fn from_ledger(
        year: i32,
        income: &[BalanceLine],
        balance: &[BalanceLine],
        dividends: &Dividends,
    ) -> Year {
        let mut ore: BTreeMap<&'static str, i64> = BTreeMap::new();
        let mut obstacles = Vec::new();
        let mut take = |line: &BalanceLine| {
            if line.balance_ore == 0 {
                return;
            }
            let class = class_of(&line.number);
            match line_for(&line.number) {
                Some(key) => {
                    let n: u32 = line.number[..4].parse().unwrap_or(0);
                    let negate = matches!(class, Some(2 | 3)) || (8000..=8099).contains(&n);
                    let presented = if negate {
                        -line.balance_ore
                    } else {
                        line.balance_ore
                    };
                    *ore.entry(key).or_default() += presented;
                }
                None => obstacles.push(format!(
                    "Konto {} {} har saldo {} kr i {year} og hører ikke til noen linje i årsregnskapet. Flytt beløpet til en konto i standard kontoplan.",
                    line.number,
                    line.name,
                    kroner(line.balance_ore)
                )),
            }
        };
        for line in income {
            if matches!(class_of(&line.number), Some(3..=8)) && !is_allocation(&line.number) {
                take(line);
            }
        }
        for line in balance {
            // Classes 1–2 are the balance; 0, 9 and anything not starting
            // with a digit land on no line and so become obstacles.
            if !matches!(class_of(&line.number), Some(3..=8)) {
                take(line);
            }
        }
        let undisposed: i64 = -balance
            .iter()
            .filter(|l| matches!(class_of(&l.number), Some(3..=8)))
            .map(|l| l.balance_ore)
            .sum::<i64>();
        if undisposed != 0 {
            obstacles.push(format!(
                "{} kr står udisponert per 31.12.{year}: et regnskapsår er ikke avsluttet. Avslutt året under Administrasjon → Periode før årsregnskapet sendes.",
                kroner(undisposed)
            ));
        }

        if dividends.unregistered_ore != 0 {
            obstacles.push(format!(
                "{} kr er ført mellom egenkapitalen og skyldig utbytte (2800) i {year} uten et registrert utbyttevedtak. Tilbakefør bilaget, og registrer vedtaket under Aksjonærer.",
                kroner(dividends.unregistered_ore)
            ));
        }

        let mut y = Year {
            amounts: ore.into_iter().map(|(k, v)| (k, kroner(v))).collect(),
            rounding_kr: 0,
            obstacles,
        };
        // NS 4102's own allocation accounts, from imported books. The rest of
        // group 88–89 is what is left for annen egenkapital and udekket tap.
        let allocated = |prefix: &str| -> i64 {
            let ore = income
                .iter()
                .filter(|l| l.number.starts_with(prefix))
                .map(|l| l.balance_ore)
                .sum::<i64>();
            kroner(ore)
        };
        let group_contribution = allocated("893");
        for (key, kr) in [
            ("overfoeringFond", allocated("890")),
            (
                "ordinaertUtbytte",
                kroner(dividends.ordinary_ore + dividends.adjustment_ore),
            ),
            ("tilleggsutbytte", kroner(dividends.additional_ore)),
            (
                "ekstraordinaertUtbytte",
                kroner(dividends.extraordinary_ore),
            ),
            ("mottattKonsernbidrag", (-group_contribution).max(0)),
            ("avgittKonsernbidrag", group_contribution.max(0)),
            ("fondsemisjon", allocated("895")),
        ] {
            y.set(key, kr);
        }
        y.compute_sums();
        let difference = y.get("sumEiendeler") - y.get("sumEgenkapitalGjeld");
        // Each rounded balance line moves its side by at most half a
        // krone, so anything larger is a ledger that does not balance, not
        // rounding. An undisposed result is itself the gap, and already said.
        let rounded_lines = LINES
            .iter()
            .filter(|l| !l.sum && l.path.starts_with("balanse") && y.get(l.key) != 0)
            .count() as u64;
        if undisposed == 0 && difference.unsigned_abs() * 2 > rounded_lines {
            y.obstacles.push(format!(
                "Balansen for {year} går ikke opp: eiendelene er {} kr og egenkapital og gjeld {} kr.",
                y.get("sumEiendeler"),
                y.get("sumEgenkapitalGjeld")
            ));
        } else if undisposed == 0 && difference != 0 {
            *y.amounts.entry("annenEgenkapital").or_default() += difference;
            y.rounding_kr = difference;
        }

        // A negative annen egenkapital is an udekket tap (rskl. § 6-2).
        // Moved after the rounding, so a remainder cannot leave −1 behind.
        let other_equity = y.get("annenEgenkapital");
        if other_equity < 0 {
            y.set("annenEgenkapital", 0);
            *y.amounts.entry("udekketTap").or_default() += other_equity;
        }
        // The disposition says the same as the balance: the part of the
        // result that changed the uncovered loss is udekket tap, the rest
        // went to annen egenkapital. The year moved the result less what
        // went elsewhere to 2050 (docs/arsavslutning.md), so the opening
        // is the closing less that.
        let retained = y.get("aarsresultat") - y.allocated_elsewhere();
        let uncovered = other_equity.min(0) - (other_equity - retained).min(0);
        y.set("overfoeringUdekketTap", uncovered);
        y.compute_sums();
        y
    }

    fn set(&mut self, key: &'static str, value: i64) {
        self.amounts.insert(key, value);
    }

    /// The part of the result that did not go to annen egenkapital or
    /// udekket tap. A received konsernbidrag adds to what there is to
    /// distribute (the form's own formula subtracts it).
    fn allocated_elsewhere(&self) -> i64 {
        self.sum(&[
            "overfoeringFond",
            "ordinaertUtbytte",
            "tilleggsutbytte",
            "ekstraordinaertUtbytte",
            "avgittKonsernbidrag",
            "fondsemisjon",
        ]) - self.get("mottattKonsernbidrag")
    }

    fn compute_sums(&mut self) {
        let s = |y: &Year, k: &[&str]| y.sum(k);
        self.set(
            "driftsinntektSum",
            s(self, &["salgsinntekt", "driftsinntekt"]),
        );
        self.set(
            "sumDriftskostnad",
            s(
                self,
                &[
                    "varekostnad",
                    "loennskostnad",
                    "avskrivning",
                    "nedskrivning",
                    "annenDriftskostnad",
                ],
            ),
        );
        self.set(
            "driftsresultat",
            self.get("driftsinntektSum") - self.get("sumDriftskostnad"),
        );
        self.set(
            "sumFinansinntekter",
            s(
                self,
                &[
                    "investeringDatterforetakTilknyttetSelskap",
                    "andreInvesteringer",
                    "renteinntektSammeKonsern",
                    "annenRenteinntekt",
                    "annenFinansinntekt",
                    "verdioekningFinansielleInstrumenter",
                ],
            ),
        );
        self.set(
            "sumFinanskostnader",
            s(
                self,
                &[
                    "verdireduksjonFinansielleInstrumenter",
                    "nedskrivningFinansielleEiendeler",
                    "rentekostnad",
                    "annenRentekostnad",
                    "annenFinanskostnad",
                ],
            ),
        );
        self.set(
            "nettoFinans",
            self.get("sumFinansinntekter") - self.get("sumFinanskostnader"),
        );
        self.set(
            "resultatFoerSkattekostnad",
            self.get("driftsresultat") + self.get("nettoFinans"),
        );
        self.set(
            "aarsresultat",
            self.get("resultatFoerSkattekostnad") - self.get("skattekostnad"),
        );
        // What no other line took. `from_ledger` splits off the udekket tap.
        self.set(
            "overfoeringTilFraAnnenEgenkapital",
            self.get("aarsresultat")
                - self.allocated_elsewhere()
                - self.get("overfoeringUdekketTap"),
        );
        self.set("sumOverfoeringerOgDisponeringer", self.get("aarsresultat"));

        self.set(
            "sumImmaterielleEiendeler",
            s(
                self,
                &[
                    "forskningUtvikling",
                    "konsesjonerPatenterLisenserVaremerkerRettigheter",
                    "utsattSkattefordel",
                    "goodwill",
                ],
            ),
        );
        self.set(
            "sumVarigeDriftsmidler",
            s(
                self,
                &[
                    "tomterBygningerAnnenFastEiendom",
                    "maskinAnlegg",
                    "skipRiggFly",
                    "driftsloesoereInventarVerktoeyKontormaskin",
                ],
            ),
        );
        self.set(
            "sumFinansielleAnleggsmidler",
            s(
                self,
                &[
                    "investeringDatterselskap",
                    "investeringAnnetForetakSammeKonsern",
                    "laanForetakSammeKonsern",
                    "investeringTilknyttetSelskap",
                    "laanTilknyttetSelskapFelleskontrollertVirksomhet",
                    "investeringAksjerAndeler",
                    "obligasjon",
                    "annenFordring",
                ],
            ),
        );
        self.set(
            "sumAnleggsmidler",
            s(
                self,
                &[
                    "sumImmaterielleEiendeler",
                    "sumVarigeDriftsmidler",
                    "sumFinansielleAnleggsmidler",
                ],
            ),
        );
        self.set("sumVarer", self.get("lagerbeholdning"));
        self.set(
            "sumFordringer",
            s(
                self,
                &[
                    "kundefordringer",
                    "andreFordringer",
                    "konsernfordringer",
                    "kravInnbetalingSelskapskapital",
                ],
            ),
        );
        self.set(
            "sumInvesteringer",
            s(
                self,
                &[
                    "markedsbaserteAksjer",
                    "markedsbaserteObligasjoner",
                    "andreFinansielleInstrumenter",
                ],
            ),
        );
        self.set(
            "sumBankinnskuddKontanter",
            self.get("bankinnskuddKontanter"),
        );
        self.set(
            "sumOmloepsmidler",
            s(
                self,
                &[
                    "sumVarer",
                    "sumFordringer",
                    "sumInvesteringer",
                    "sumBankinnskuddKontanter",
                ],
            ),
        );
        self.set(
            "sumEiendeler",
            s(self, &["sumAnleggsmidler", "sumOmloepsmidler"]),
        );

        self.set(
            "sumInnskuttEgenkapital",
            s(
                self,
                &[
                    "selskapskapital",
                    "egneAksjer",
                    "overkursfond",
                    "annenInnskuttEgenkapital",
                ],
            ),
        );
        self.set(
            "sumOpptjentEgenkapital",
            s(self, &["fond", "annenEgenkapital", "udekketTap"]),
        );
        self.set(
            "sumEgenkapital",
            s(self, &["sumInnskuttEgenkapital", "sumOpptjentEgenkapital"]),
        );
        self.set(
            "sumAvsetningerForpliktelser",
            s(
                self,
                &[
                    "pensjonsforpliktelse",
                    "utsattSkatt",
                    "andreAvsetningerForpliktelser",
                ],
            ),
        );
        self.set(
            "sumAnnenLangsiktigGjeld",
            s(
                self,
                &[
                    "langsiktigKonvertibleLaan",
                    "obligasjonslaan",
                    "langsiktigGjeldKredittinstitusjoner",
                    "langsiktigKonserngjeld",
                    "ansvarligLaanekapital",
                    "oevrigLangsiktigGjeld",
                ],
            ),
        );
        self.set(
            "sumLangsiktigGjeld",
            s(
                self,
                &["sumAvsetningerForpliktelser", "sumAnnenLangsiktigGjeld"],
            ),
        );
        self.set(
            "sumKortsiktigGjeld",
            s(
                self,
                &[
                    "kortsiktigKonvertibleLaan",
                    "sertifikatlaan",
                    "kortsiktigGjeldKredittinstitusjoner",
                    "leverandoergjeld",
                    "betalbarSkatt",
                    "skyldigeOffentligeAvgifter",
                    "utbytte",
                    "kortsiktigKonserngjeld",
                    "annenKortsiktigGjeld",
                ],
            ),
        );
        self.set(
            "sumGjeld",
            s(self, &["sumLangsiktigGjeld", "sumKortsiktigGjeld"]),
        );
        self.set(
            "sumEgenkapitalGjeld",
            s(self, &["sumEgenkapital", "sumGjeld"]),
        );
    }

    pub fn is_empty(&self) -> bool {
        self.amounts.values().all(|v| *v == 0)
    }
}

/// The underskjema: this year and, when the ledger has one, last year's
/// comparative figures (rskl. § 6-6).
pub struct SubForm {
    pub this_year: Year,
    pub last_year: Option<Year>,
    /// Gjennomsnittlig antall årsverk — the one note a small company must
    /// give IN the form, not as an attachment (the app's own text).
    pub employees_fte: Option<String>,
}

impl SubForm {
    /// Every obstacle of both years. Empty = the file can be produced.
    pub fn obstacles(&self) -> Vec<String> {
        let mut all = self.this_year.obstacles.clone();
        if let Some(last) = &self.last_year {
            all.extend(last.obstacles.iter().cloned());
        }
        all
    }

    /// The lines the form carries, in reading order: every line with an
    /// amount either year, plus the schema's required totals.
    pub fn rows(&self) -> impl Iterator<Item = &'static LineDef> + '_ {
        LINES.iter().filter(|l| self.written(l.key))
    }

    fn written(&self, key: &str) -> bool {
        REQUIRED.contains(&key)
            || self.this_year.get(key) != 0
            || self.last_year.as_ref().is_some_and(|y| y.get(key) != 0)
    }
}

const SUB_NS: &str = "http://schema.brreg.no/regnsys/aarsregnskap_vanlig/underskjema";
const MAIN_NS: &str = "http://schema.brreg.no/regnsys/aarsregnskap_vanlig";

fn orid_leaf(x: &mut Xml, tag: &str, orid: u32, value: &str) {
    x.raw(&format!(
        "{}<{tag} orid=\"{orid}\">{}</{tag}>",
        "  ".repeat(x.depth),
        escape(value)
    ));
}

/// A group of the underskjema tree, children in insertion order.
#[derive(Default)]
struct Node {
    children: Vec<(&'static str, Node)>,
    line: Option<&'static LineDef>,
}

impl Node {
    fn insert(&mut self, segments: &[&'static str], line: &'static LineDef) {
        let Some((head, rest)) = segments.split_first() else {
            self.line = Some(line);
            return;
        };
        let i = match self.children.iter().position(|(name, _)| name == head) {
            Some(i) => i,
            None => {
                self.children.push((head, Node::default()));
                self.children.len() - 1
            }
        };
        self.children[i].1.insert(rest, line);
    }
}

fn write_node(x: &mut Xml, name: &str, node: &Node, form: &SubForm) {
    if let Some(line) = node.line {
        x.open(name);
        orid_leaf(
            x,
            "aarets",
            line.orid_this,
            &form.this_year.get(line.key).to_string(),
        );
        if let Some(last) = &form.last_year {
            orid_leaf(
                x,
                "fjoraarets",
                line.orid_last,
                &last.get(line.key).to_string(),
            );
        }
        x.close(name);
        return;
    }
    x.open(name);
    let mut children: Vec<&(&str, Node)> = node.children.iter().collect();
    children.sort_by_key(|(_, n)| !n.line.is_some_and(|l| TOTALS_FIRST.contains(&l.key)));
    for (child, n) in children {
        write_node(x, child, n, form);
    }
    x.close(name);
}

/// Renders the underskjema (RR0002U, dataFormatId 758 / 51980). Refuses
/// while any obstacle stands: a filing with an unplaced account or an
/// undisposed result would not show what the ledger shows.
pub fn render_sub_form(form: &SubForm) -> Result<String, String> {
    let obstacles = form.obstacles();
    if !obstacles.is_empty() {
        return Err(obstacles.join(" "));
    }
    let fte = match &form.employees_fte {
        Some(text) => Some(fte_decimal(text).ok_or_else(|| {
            format!("Antall årsverk «{text}» er ikke et tall med høyst to desimaler.")
        })?),
        None => None,
    };
    let mut tree = Node::default();
    for line in form.rows() {
        let segments: Vec<&'static str> = line.path.split('/').collect();
        tree.insert(&segments, line);
    }
    let mut x = Xml::new();
    x.raw(r#"<?xml version="1.0" encoding="utf-8"?>"#);
    x.open(&format!(
        r#"melding xmlns="{SUB_NS}" dataFormatId="758" dataFormatVersion="51980" versjon="1.1" tjenestehandling="aarsregnskap_vanlig_underskjema" tjeneste="regnskap""#
    ));
    x.open("Rapport-RR0002U");
    x.open("aarsregnskap");
    orid_leaf(&mut x, "regnskapstype", 25942, "S");
    orid_leaf(&mut x, "valuta", 34984, "NOK");
    orid_leaf(&mut x, "valoer", 28974, "H");
    x.close("aarsregnskap");
    x.close("Rapport-RR0002U");
    x.open("Skjemainnhold-RR0002U");
    for (name, node) in &tree.children {
        write_node(&mut x, name, node, form);
    }
    if let Some(fte) = &fte {
        x.open("noter");
        x.open("noteAarsverkTjenestePensjon");
        orid_leaf(&mut x, "antallAarsverk", 37467, fte);
        x.close("noteAarsverkTjenestePensjon");
        x.close("noter");
    }
    x.close("Skjemainnhold-RR0002U");
    x.close("melding");
    Ok(x.out)
}

/// The employee count as Brønnøysund's January 2027 XSD types it:
/// `xs:decimal` with at most 9 digits, 2 of them after a decimal POINT.
/// Today's model is a 12-character string that takes either, so writing
/// the point satisfies both; the user may still type the Norwegian comma.
fn fte_decimal(text: &str) -> Option<String> {
    let t = text.trim().replacen(',', ".", 1);
    let (whole, frac) = t.split_once('.').unwrap_or((&t, ""));
    let digits = |s: &str| s.chars().all(|c| c.is_ascii_digit());
    (!whole.is_empty()
        && whole.len() <= 7
        && digits(whole)
        && digits(frac)
        && frac.len() <= 2
        && (!frac.is_empty() || !t.contains('.')))
    .then_some(t)
}

/// What the hovedskjema says beyond the figures. Everything here is a
/// statement by the company, never derived: the board adopts the
/// accounts (rskl. § 3-1) and the company knows whether it opted out of
/// audit (asl. § 7-6).
pub struct MainForm {
    pub orgnumber: String,
    /// Enhetsregisterets organisasjonsform, e.g. «AS».
    pub org_form: String,
    pub name: String,
    pub year: i32,
    pub period_start: NaiveDate,
    pub period_end: NaiveDate,
    pub adopted_on: NaiveDate,
    /// The representative who confirms the adoption (max 70 characters).
    pub confirmed_by: String,
    pub small_company: bool,
    pub audit_opted_out: bool,
    pub prepared_by_authorized_accountant: bool,
    /// `noteMaskinellBehandling`: required, «10» or «20» per the app's own
    /// validation, meaning NOT published (docs/aarsregnskap.md). The
    /// caller passes it; this module does not guess.
    pub machine_note_code: String,
    /// `systemNavn`, «a constant set by the organization operating the
    /// software» (the app's text); never «altinn».
    pub system_name: String,
}

fn yes_no(b: bool) -> &'static str {
    if b { "ja" } else { "nei" }
}

/// Renders the hovedskjema (RR0002H, dataFormatId 1266 / 51820) for a
/// company account (selskapsregnskap) after regnskapslovens alminnelige
/// regler, not a parent company — the only case regnmed supports.
pub fn render_main_form(m: &MainForm) -> Result<String, String> {
    if !matches!(m.machine_note_code.as_str(), "10" | "20") {
        return Err("noteMaskinellBehandling må være 10 eller 20.".into());
    }
    if m.orgnumber.len() != 9 || !m.orgnumber.chars().all(|c| c.is_ascii_digit()) {
        return Err(format!(
            "Organisasjonsnummeret «{}» har ikke ni sifre.",
            m.orgnumber
        ));
    }
    let confirmed_by = m.confirmed_by.trim();
    if confirmed_by.is_empty() || confirmed_by.chars().count() > 70 {
        return Err("Oppgi hvem som bekrefter fastsettelsen (høyst 70 tegn).".into());
    }
    if m.adopted_on <= m.period_end {
        return Err("Fastsettelsesdatoen må være etter regnskapsårets slutt.".into());
    }
    let system_name = m.system_name.trim();
    if system_name.is_empty()
        || system_name.len() > 50
        || system_name.eq_ignore_ascii_case("altinn")
    {
        return Err("Systemnavnet må være satt, høyst 50 tegn, og ikke «altinn».".into());
    }
    let org_form = m.org_form.trim();
    if org_form.is_empty() || org_form.chars().count() > 35 {
        return Err("Organisasjonsformen mangler.".into());
    }
    let name: String = m.name.trim().chars().take(175).collect();
    if name.is_empty() {
        return Err("Selskapets navn mangler.".into());
    }

    let mut x = Xml::new();
    x.raw(r#"<?xml version="1.0" encoding="utf-8"?>"#);
    x.open(&format!(
        r#"melding xmlns="{MAIN_NS}" dataFormatId="1266" dataFormatVersion="51820" tjenestehandling="aarsregnskap_vanlig" tjeneste="regnskap""#
    ));
    x.open("Innsender");
    x.open("enhet");
    orid_leaf(&mut x, "organisasjonsnummer", 18, &m.orgnumber);
    orid_leaf(&mut x, "organisasjonsform", 756, org_form);
    orid_leaf(&mut x, "navn", 1, &name);
    x.close("enhet");
    x.open("opplysningerInnsending");
    orid_leaf(
        &mut x,
        "noteMaskinellBehandling",
        37499,
        &m.machine_note_code,
    );
    orid_leaf(&mut x, "systemNavn", 39007, system_name);
    x.close("opplysningerInnsending");
    x.close("Innsender");
    x.open("Skjemainnhold");
    x.open("regnskapsperiode");
    orid_leaf(&mut x, "regnskapsaar", 17102, &m.year.to_string());
    orid_leaf(&mut x, "regnskapsstart", 17103, &m.period_start.to_string());
    orid_leaf(&mut x, "regnskapsslutt", 17104, &m.period_end.to_string());
    x.close("regnskapsperiode");
    x.open("konsern");
    orid_leaf(&mut x, "morselskap", 4168, "nei");
    x.close("konsern");
    x.open("regnskapsprinsipper");
    orid_leaf(&mut x, "smaaForetak", 8079, yes_no(m.small_company));
    // «nei» is the app's code for regnskapslovens alminnelige regler
    // (options `regnskapsregler`: nei = alminnelig, ja = IFRS).
    orid_leaf(&mut x, "regnskapsreglerSelskap", 25021, "nei");
    x.close("regnskapsprinsipper");
    x.open("fastsettelse");
    orid_leaf(&mut x, "fastsettelsedato", 17105, &m.adopted_on.to_string());
    orid_leaf(
        &mut x,
        "bekreftendeSelskapsrepresentant",
        19023,
        confirmed_by,
    );
    x.close("fastsettelse");
    x.open("revisjonRegnskapsfoerer");
    orid_leaf(
        &mut x,
        "aarsregnskapIkkeRevideres",
        34669,
        yes_no(m.audit_opted_out),
    );
    orid_leaf(
        &mut x,
        "aarsregnskapUtarbeidetAutorisertRegnskapsfoerer",
        34670,
        yes_no(m.prepared_by_authorized_accountant),
    );
    x.close("revisjonRegnskapsfoerer");
    x.close("Skjemainnhold");
    x.close("melding");
    Ok(x.out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::statements::ALLOCATION_ACCOUNT;

    const NONE: Dividends = Dividends {
        ordinary_ore: 0,
        adjustment_ore: 0,
        additional_ore: 0,
        extraordinary_ore: 0,
        unregistered_ore: 0,
    };
    use serde_json::{Value, json};

    const SUB_SCHEMA: &str = include_str!("../../../docs/aarsregnskap/Underskjema.schema.json");
    const MAIN_SCHEMA: &str = include_str!("../../../docs/aarsregnskap/Hovedskjema.schema.json");

    // ------------------------------------------------ schema validation
    //
    // Brreg does not publish the XSDs. The app serves JSON Schemas that
    // Altinn Studio generated from them, carrying the XSD's element
    // order, attributes and orid constants. Validation is two steps:
    // (1) walk the XML against the schema, checking every element exists
    // where it stands and comes in the schema's sequence order, and turn
    // it into the JSON shape the schema describes; (2) hand that JSON to
    // a real JSON Schema validator (types, ranges, enums, required, orid
    // consts).

    /// A JSON value that keeps object key ORDER (serde_json's map sorts).
    enum Ordered {
        Obj(Vec<(String, Ordered)>),
        Other,
    }

    impl<'de> serde::Deserialize<'de> for Ordered {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct V;
            impl<'de> serde::de::Visitor<'de> for V {
                type Value = Ordered;
                fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                    f.write_str("json")
                }
                fn visit_map<A: serde::de::MapAccess<'de>>(
                    self,
                    mut m: A,
                ) -> Result<Ordered, A::Error> {
                    let mut out = Vec::new();
                    while let Some((k, v)) = m.next_entry::<String, Ordered>()? {
                        out.push((k, v));
                    }
                    Ok(Ordered::Obj(out))
                }
                fn visit_seq<A: serde::de::SeqAccess<'de>>(
                    self,
                    mut s: A,
                ) -> Result<Ordered, A::Error> {
                    while s.next_element::<Ordered>()?.is_some() {}
                    Ok(Ordered::Other)
                }
                fn visit_bool<E>(self, _: bool) -> Result<Ordered, E> {
                    Ok(Ordered::Other)
                }
                fn visit_i64<E>(self, _: i64) -> Result<Ordered, E> {
                    Ok(Ordered::Other)
                }
                fn visit_u64<E>(self, _: u64) -> Result<Ordered, E> {
                    Ok(Ordered::Other)
                }
                fn visit_f64<E>(self, _: f64) -> Result<Ordered, E> {
                    Ok(Ordered::Other)
                }
                fn visit_str<E>(self, _: &str) -> Result<Ordered, E> {
                    Ok(Ordered::Other)
                }
                fn visit_unit<E>(self) -> Result<Ordered, E> {
                    Ok(Ordered::Other)
                }
            }
            d.deserialize_any(V)
        }
    }

    struct Schema {
        value: Value,
        /// Property names per definition, in the schema's order.
        order: BTreeMap<String, Vec<String>>,
    }

    impl Schema {
        fn load(text: &str) -> Schema {
            let value: Value = serde_json::from_str(text).unwrap();
            let ordered: Ordered = serde_json::from_str(text).unwrap();
            let mut order = BTreeMap::new();
            let Ordered::Obj(top) = ordered else { panic!() };
            for (k, defs) in top {
                if k != "$defs" {
                    continue;
                }
                let Ordered::Obj(defs) = defs else { panic!() };
                for (name, def) in defs {
                    let mut props = Vec::new();
                    collect_props(&def, &mut props);
                    order.insert(name, props);
                }
            }
            Schema { value, order }
        }

        fn def(&self, name: &str) -> &Value {
            &self.value["$defs"][name]
        }

        /// The definition's properties, merged across `allOf`.
        fn props(&self, name: &str) -> serde_json::Map<String, Value> {
            let def = self.def(name);
            let mut out = serde_json::Map::new();
            let parts = def["allOf"]
                .as_array()
                .cloned()
                .unwrap_or_else(|| vec![def.clone()]);
            for p in parts {
                if let Some(props) = p["properties"].as_object() {
                    out.extend(props.clone());
                }
            }
            out
        }
    }

    /// Property names in order. Only the two roots use `allOf`, which
    /// `Ordered` does not keep; `validate` checks their elements itself.
    fn collect_props(def: &Ordered, out: &mut Vec<String>) {
        let Ordered::Obj(fields) = def else { return };
        for (k, v) in fields {
            if let ("properties", Ordered::Obj(props)) = (k.as_str(), v) {
                out.extend(props.iter().map(|(name, _)| name.clone()));
            }
        }
    }

    fn ref_name(v: &Value) -> Option<String> {
        v["$ref"]
            .as_str()
            .or(v["items"]["$ref"].as_str())
            .map(|r| r.rsplit('/').next().unwrap().to_string())
    }

    struct Elem {
        name: String,
        attrs: Vec<(String, String)>,
        children: Vec<Elem>,
        text: String,
    }

    fn parse(xml: &str) -> Elem {
        use quick_xml::Reader;
        use quick_xml::events::Event;
        let mut reader = Reader::from_str(xml);
        let mut stack: Vec<Elem> = vec![Elem {
            name: String::new(),
            attrs: vec![],
            children: vec![],
            text: String::new(),
        }];
        loop {
            match reader.read_event().unwrap() {
                Event::Start(e) => stack.push(Elem {
                    name: e.name().as_ref().to_string(),
                    attrs: e
                        .attributes()
                        .map(|a| {
                            let a = a.unwrap();
                            (
                                a.key.as_ref().to_string(),
                                a.normalized_value(quick_xml::XmlVersion::Explicit1_0)
                                    .unwrap()
                                    .into_owned(),
                            )
                        })
                        .collect(),
                    children: vec![],
                    text: String::new(),
                }),
                Event::Text(t) => stack.last_mut().unwrap().text.push_str(&t),
                Event::GeneralRef(name) => stack
                    .last_mut()
                    .unwrap()
                    .text
                    .push_str(&quick_xml::escape::unescape(&format!("&{};", &*name)).unwrap()),
                Event::End(_) => {
                    let done = stack.pop().unwrap();
                    stack.last_mut().unwrap().children.push(done);
                }
                Event::Eof => break,
                _ => {}
            }
        }
        stack.pop().unwrap().children.pop().unwrap()
    }

    /// Turns `elem` (of schema definition `def`) into the schema's JSON
    /// shape, panicking on an unknown element or one out of order.
    fn convert(schema: &Schema, elem: &Elem, def: &str, at: &str) -> Value {
        let props = schema.props(def);
        let order = schema.order.get(def).cloned().unwrap_or_default();
        let mut out = serde_json::Map::new();
        for (k, v) in &elem.attrs {
            if k == "xmlns" {
                continue;
            }
            assert!(props.contains_key(k), "{at}: ukjent attributt {k}");
            out.insert(k.clone(), json!(v));
        }
        if let Some(value) = props.get("value") {
            let simple = ref_name(value).unwrap();
            let text = elem.text.trim();
            let v = if schema.def(&simple)["type"] == "integer" {
                json!(
                    text.parse::<i64>()
                        .unwrap_or_else(|_| panic!("{at}: «{text}» er ikke et heltall"))
                )
            } else {
                json!(text)
            };
            out.insert("value".into(), v);
            assert!(elem.children.is_empty(), "{at}: et blad med barn");
            return Value::Object(out);
        }
        let mut last = None;
        for child in &elem.children {
            let here = format!("{at}/{}", child.name);
            let prop = props
                .get(&child.name)
                .unwrap_or_else(|| panic!("{here}: finnes ikke i skjemaet"));
            if let Some(i) = order.iter().position(|p| *p == child.name) {
                assert!(last.is_none_or(|l| i > l), "{here}: står i feil rekkefølge");
                last = Some(i);
            }
            let child_def = ref_name(prop).unwrap_or_else(|| panic!("{here}: ingen type"));
            let v = convert(schema, child, &child_def, &here);
            if prop["type"] == "array" {
                out.entry(child.name.clone())
                    .or_insert_with(|| json!([]))
                    .as_array_mut()
                    .unwrap()
                    .push(v);
            } else {
                out.insert(child.name.clone(), v);
            }
        }
        Value::Object(out)
    }

    /// The root definitions use `allOf` (attributes, then elements), which
    /// the order map cannot see into, so their element order is checked
    /// here by hand against the schema text's own sequence.
    fn validate(xml: &str, schema_text: &str) -> Result<(), String> {
        let schema = Schema::load(schema_text);
        let root = parse(xml);
        assert_eq!(root.name, schema.value["@xsdRootElement"]);
        let ns = root
            .attrs
            .iter()
            .find(|(k, _)| k == "xmlns")
            .map(|(_, v)| v.as_str());
        assert_eq!(ns, schema.value["@xsdNamespaces"][""].as_str(), "navnerom");
        let root_def = ref_name(&schema.value["oneOf"][0]).unwrap();
        let names: Vec<&str> = root.children.iter().map(|c| c.name.as_str()).collect();
        let elements: Vec<String> = schema.def(&root_def)["allOf"][1]["required"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        assert_eq!(names, elements, "rotens elementer");
        let json = convert(&schema, &root, &root_def, &root.name);

        let mut schemas = boon::Schemas::new();
        // The schema's $id is the relative «schema.json», so it needs a base URL.
        let mut compiler = boon::Compiler::new();
        compiler
            .add_resource("https://regnmed.invalid/schema.json", schema.value.clone())
            .unwrap();
        let id = compiler
            .compile("https://regnmed.invalid/schema.json", &mut schemas)
            .unwrap();
        schemas.validate(&json, id).map_err(|e| format!("{e:#}"))?;
        official_xsd(xml, schema_text == MAIN_SCHEMA)
    }

    /// Brønnøysund's own XSDs (docs/aarsregnskap/, from brreg/docs): the
    /// current model and the one published for January 2027. The JSON
    /// schema above is what the app runs today; the XSDs are the
    /// authority and catch what JSON cannot type, such as the 2027
    /// `xs:decimal` notes. Skips when xmllint is absent (CI has it).
    fn official_xsd(xml: &str, main: bool) -> Result<(), String> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let docs = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/aarsregnskap");
        let base = if main {
            "RR-0002_1266-51820"
        } else {
            "RR-0002-U_758-51980"
        };
        let dir = std::env::temp_dir().join("regnmed-aarsregnskap-test");
        std::fs::create_dir_all(&dir).unwrap();
        // One file per call: parallel tests may validate identical XML.
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let file = dir.join(format!("{}-{n}.xml", std::process::id()));
        // The running app's model requires `versjon="1.1"` on the
        // underskjema root, and TT02 took it; neither published XSD
        // declares it, so its strict anyAttribute would refuse it.
        std::fs::write(&file, xml.replacen(r#" versjon="1.1""#, "", 1)).unwrap();
        for xsd in [
            format!("{docs}/{base}.xsd"),
            format!("{docs}/{base}_januar_2027.xsd"),
        ] {
            let output = match std::process::Command::new("xmllint")
                .args(["--noout", "--schema", &xsd])
                .arg(&file)
                .output()
            {
                Ok(output) => output,
                Err(_) => {
                    eprintln!("xmllint not installed -- skipping XSD validation");
                    return Ok(());
                }
            };
            if !output.status.success() {
                return Err(format!(
                    "{xsd}: {}",
                    String::from_utf8_lossy(&output.stderr)
                ));
            }
        }
        Ok(())
    }

    // ------------------------------------------------------- fixtures

    fn line(number: &str, balance_ore: i64) -> BalanceLine {
        BalanceLine {
            number: number.into(),
            name: format!("Konto {number}"),
            balance_ore,
        }
    }

    /// A small AS, year closed: aksjekapital 30 000, sales 200 000,
    /// costs, tax 22 000 to 2500, result to 2050. Ledger signs.
    fn closed_year() -> (Vec<BalanceLine>, Vec<BalanceLine>) {
        let income = vec![
            line("3000", -200_000_00),
            line("4300", 50_000_00),
            line("5000", 40_000_00),
            line("6010", 5_000_00),
            line("6300", 6_000_00),
            line("8050", -1_000_00),
            line("8150", 0),
            line("8300", 22_000_00),
            line(ALLOCATION_ACCOUNT, 78_000_00),
        ];
        let balance = vec![
            line("1230", 20_000_00),
            line("1500", 25_000_00),
            line("1920", 100_000_00),
            line("2000", -30_000_00),
            line("2050", -78_000_00),
            line("2400", -10_000_00),
            line("2500", -22_000_00),
            line("2740", -5_000_00),
            // classes 3–8 accumulated: sum is zero after the disposition
            line("3000", -200_000_00),
            line("4300", 50_000_00),
            line("5000", 40_000_00),
            line("6010", 5_000_00),
            line("6300", 6_000_00),
            line("8050", -1_000_00),
            line("8300", 22_000_00),
            line(ALLOCATION_ACCOUNT, 78_000_00),
        ];
        (income, balance)
    }

    fn sub_form() -> SubForm {
        let (income, balance) = closed_year();
        SubForm {
            this_year: Year::from_ledger(2026, &income, &balance, &NONE),
            last_year: None,
            employees_fte: Some("1,5".into()),
        }
    }

    fn main_form() -> MainForm {
        MainForm {
            orgnumber: "311032240".into(),
            org_form: "AS".into(),
            name: "Testselskap & Sønn AS".into(),
            year: 2026,
            period_start: NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
            period_end: NaiveDate::from_ymd_opt(2026, 12, 31).unwrap(),
            adopted_on: NaiveDate::from_ymd_opt(2027, 5, 20).unwrap(),
            confirmed_by: "Kari Nordmann".into(),
            small_company: true,
            audit_opted_out: true,
            prepared_by_authorized_accountant: false,
            machine_note_code: "10".into(),
            system_name: "regnmed".into(),
        }
    }

    // ---------------------------------------------------------- tests

    #[test]
    fn every_account_lands_on_exactly_one_line_or_is_refused() {
        for n in 1000..=8999u32 {
            let hits = RANGES
                .iter()
                .filter(|(f, t, _)| (*f..=*t).contains(&n))
                .count();
            let unplaced = (8200..=8299).contains(&n) || (8400..=8999).contains(&n);
            assert_eq!(hits, usize::from(!unplaced), "konto {n}");
        }
        for (_, _, key) in RANGES {
            let def = LINES
                .iter()
                .find(|l| l.key == *key)
                .unwrap_or_else(|| panic!("{key}"));
            assert!(!def.sum, "{key} er en sum og kan ikke ha kontoer");
        }
        let mut paths: Vec<&str> = LINES.iter().map(|l| l.path).collect();
        paths.sort();
        paths.dedup();
        assert_eq!(paths.len(), LINES.len(), "to linjer med samme sti");
    }

    #[test]
    fn a_closed_year_adds_up_and_validates() {
        let form = sub_form();
        let y = &form.this_year;
        assert!(y.obstacles.is_empty(), "{:?}", y.obstacles);
        assert_eq!(y.get("salgsinntekt"), 200_000);
        assert_eq!(y.get("driftsinntektSum"), 200_000);
        assert_eq!(y.get("sumDriftskostnad"), 101_000);
        assert_eq!(y.get("driftsresultat"), 99_000);
        assert_eq!(y.get("annenRenteinntekt"), 1_000);
        assert_eq!(y.get("nettoFinans"), 1_000);
        assert_eq!(y.get("resultatFoerSkattekostnad"), 100_000);
        assert_eq!(y.get("aarsresultat"), 78_000);
        assert_eq!(y.get("overfoeringTilFraAnnenEgenkapital"), 78_000);
        assert_eq!(y.get("sumEiendeler"), 145_000);
        assert_eq!(y.get("sumEgenkapital"), 108_000);
        assert_eq!(y.get("sumKortsiktigGjeld"), 37_000);
        assert_eq!(y.get("sumEgenkapitalGjeld"), 145_000);
        assert_eq!(y.rounding_kr, 0);

        let xml = render_sub_form(&form).unwrap();
        validate(&xml, SUB_SCHEMA).unwrap_or_else(|e| panic!("{e}\n{xml}"));
        assert!(xml.contains(r#"<aarets orid="1340">200000</aarets>"#));
        assert!(xml.contains(r#"<antallAarsverk orid="37467">1.5</antallAarsverk>"#));
        assert!(
            !xml.contains("fjoraarets"),
            "ingen fjorårstall uten fjoråret"
        );
    }

    /// `aarsresultat` is the sum of rounded lines, so it may differ from
    /// the booked result by at most half a krone per line, never more.
    #[test]
    fn the_result_agrees_with_the_income_statement_within_rounding() {
        let income = vec![
            line("3000", -200_000_49),
            line("3400", -1_000_49),
            line("4300", 50_000_49),
            line("5000", 40_000_49),
            line("6300", 6_000_49),
            line("8300", 22_000_49),
        ];
        let y = Year::from_ledger(2026, &income, &[], &NONE);
        let booked = crate::statements::result(&income).annual_result_ore;
        let lines = income.len() as i64;
        assert!(
            (y.get("aarsresultat") * 100 - booked).abs() <= lines * 50,
            "{} kr mot {booked} øre",
            y.get("aarsresultat")
        );
    }

    /// An AS with 30 000 in aksjekapital loses 20 000 in its first year:
    /// the balance shows udekket tap, and the disposition must say the
    /// same, not «overført fra annen egenkapital».
    #[test]
    fn a_loss_beyond_other_equity_is_disposed_as_udekket_tap() {
        let income = vec![line("3000", -10_000_00), line("6300", 30_000_00)];
        let balance = vec![
            line("1920", 10_000_00),
            line("2000", -30_000_00),
            line("2050", 20_000_00),
        ];
        let y = Year::from_ledger(2026, &income, &balance, &NONE);
        assert!(y.obstacles.is_empty(), "{:?}", y.obstacles);
        assert_eq!(y.get("aarsresultat"), -20_000);
        assert_eq!(y.get("annenEgenkapital"), 0);
        assert_eq!(y.get("udekketTap"), -20_000);
        assert_eq!(y.get("overfoeringUdekketTap"), -20_000);
        assert_eq!(y.get("overfoeringTilFraAnnenEgenkapital"), 0);
        assert_eq!(y.get("sumOverfoeringerOgDisponeringer"), -20_000);

        // The next year earns 5 000 back: it covers part of the loss.
        let income = vec![line("3000", -5_000_00)];
        let balance = vec![
            line("1920", 15_000_00),
            line("2000", -30_000_00),
            line("2050", 15_000_00),
        ];
        let next = Year::from_ledger(2027, &income, &balance, &NONE);
        assert_eq!(next.get("overfoeringUdekketTap"), 5_000);
        assert_eq!(next.get("overfoeringTilFraAnnenEgenkapital"), 0);
        assert_eq!(next.get("udekketTap"), -15_000);

        let form = SubForm {
            this_year: next,
            last_year: Some(y),
            employees_fte: None,
        };
        let xml = render_sub_form(&form).unwrap();
        validate(&xml, SUB_SCHEMA).unwrap_or_else(|e| panic!("{e}\n{xml}"));
        assert!(xml.contains(r#"<aarets orid="185">5000</aarets>"#), "{xml}");
    }

    #[test]
    fn a_negative_rounding_remainder_does_not_leave_minus_one() {
        // Two assets of 1,49 round down to 1 kr each, aksjekapital 2,98
        // rounds up to 3: the −1 kr remainder must not sit on annen
        // egenkapital as −1, it is an udekket tap.
        let balance = vec![line("1920", 1_49), line("1500", 1_49), line("2000", -2_98)];
        let y = Year::from_ledger(2026, &[], &balance, &NONE);
        assert_eq!(y.rounding_kr, -1);
        assert_eq!(y.get("annenEgenkapital"), 0, "{:?}", y.amounts);
        assert_eq!(y.get("udekketTap"), -1);
        assert_eq!(y.get("sumEiendeler"), y.get("sumEgenkapitalGjeld"));
    }

    #[test]
    fn a_balance_outside_classes_1_to_8_is_an_obstacle() {
        let balance = vec![line("1920", 100_00), line("9000", -100_00)];
        let y = Year::from_ledger(2026, &[], &balance, &NONE);
        assert!(
            y.obstacles.iter().any(|o| o.contains("Konto 9000")),
            "{:?}",
            y.obstacles
        );
    }

    /// The account plan regnmed seeds is Skatteetatens standard list
    /// (vendored for SAF-T). Every code in it must land in the section its
    /// own grouping category names, and the group lines must hold exactly
    /// the codes that say «samme konsern» — not 1565 (owner receivable),
    /// not 8040/8140.
    #[test]
    fn the_standard_accounts_land_in_their_own_category() {
        let csv = include_str!("../../../docs/saft/naeringsspesifikasjon_2025-2026.csv");
        let group_lines = [
            "konsernfordringer",
            "kortsiktigKonserngjeld",
            "langsiktigKonserngjeld",
            "laanForetakSammeKonsern",
            "investeringAnnetForetakSammeKonsern",
            "investeringDatterselskap",
            "renteinntektSammeKonsern",
            "rentekostnad",
        ];
        // Group items the oppstillingsplan has no group line for.
        let no_group_line = ["8054", "8075", "8154", "8175"];
        let mut checked = 0;
        for row in csv.lines().skip(1) {
            let cols: Vec<&str> = row.split(';').collect();
            let (category, code, text) = (cols[0], cols[3], cols[4]);
            if code.len() != 4 || !code.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            if category == "resultatDisponeringForSAF-T" {
                assert_eq!(code, ALLOCATION_ACCOUNT);
                continue;
            }
            let key = line_for(code).unwrap_or_else(|| panic!("{code} {text}"));
            let def = LINES.iter().find(|l| l.key == key).unwrap();
            let fits = match category {
                "balanseverdiForAnleggsmiddel" => def.path.contains("/balanseAnleggsmidler/"),
                "balanseverdiForOmloepsmiddel" => def.path.contains("/balanseOmloepsmidler/"),
                "egenkapital" => def
                    .path
                    .contains("/balanseEgenkapitalInnskuttOpptjentEgenkapital/"),
                "langsiktigGjeld" => def
                    .path
                    .contains("/balanseGjeldAvsetningerForpliktelserAnnenLangsiktigGjeld/"),
                "kortsiktigGjeld" => def.path.contains("/balanseKortsiktigGjeld/"),
                "salgsinntekt" => key == "salgsinntekt",
                "annenDriftsinntekt" => key == "driftsinntekt",
                "varekostnad" => key == "varekostnad",
                "loennskostnad" => key == "loennskostnad",
                "annenDriftskostnad" => {
                    def.path.contains("/kostnad/") && key != "varekostnad" && key != "loennskostnad"
                }
                "finansinntekt" => def.path.contains("/finansinntekt/"),
                "finanskostnad" => def.path.contains("/finanskostnad/"),
                "skattekostnad" => key == "skattekostnad",
                other => panic!("ukjent kategori {other} for {code}"),
            };
            assert!(fits, "{code} {text} ({category}) havnet på {key}");
            let says_group = text.contains("samme konsern") || text.contains("konsernselskap");
            let on_group_line = group_lines.contains(&key);
            if !no_group_line.contains(&code) {
                assert_eq!(on_group_line, says_group, "{code} {text} havnet på {key}");
            }
            checked += 1;
        }
        assert!(checked > 200, "bare {checked} koder sjekket");
    }

    #[test]
    fn last_years_figures_ride_along_and_validate() {
        let (income, balance) = closed_year();
        let form = SubForm {
            this_year: Year::from_ledger(2026, &income, &balance, &NONE),
            last_year: Some(Year::from_ledger(2025, &income, &balance, &NONE)),
            employees_fte: None,
        };
        let xml = render_sub_form(&form).unwrap();
        validate(&xml, SUB_SCHEMA).unwrap_or_else(|e| panic!("{e}\n{xml}"));
        assert!(xml.contains(r#"<fjoraarets orid="7965">200000</fjoraarets>"#));
    }

    /// Every line at once, so every path and orid in LINES is walked
    /// against the schema — not just the ones a small company uses.
    #[test]
    fn every_line_validates() {
        let mut income = Vec::new();
        let mut balance = Vec::new();
        let mut net = 0;
        for (from, _, _) in RANGES {
            let number = from.to_string();
            let ore = 1_000_00;
            match class_of(&number) {
                Some(1 | 2) => balance.push(line(&number, ore)),
                _ => income.push(line(&number, ore)),
            }
            if matches!(class_of(&number), Some(1 | 2)) {
                net += ore;
            }
        }
        // Balance the balance sheet against annen egenkapital.
        balance.push(line("2051", -net));
        let year = Year::from_ledger(2026, &income, &balance, &NONE);
        assert!(year.obstacles.is_empty(), "{:?}", year.obstacles);
        let form = SubForm {
            this_year: year.clone(),
            last_year: Some(year),
            employees_fte: Some("12".into()),
        };
        let xml = render_sub_form(&form).unwrap();
        validate(&xml, SUB_SCHEMA).unwrap_or_else(|e| panic!("{e}\n{xml}"));
        // The disposition's own lines have no balance account; the
        // dividend and loss-year tests walk them.
        for l in LINES
            .iter()
            .filter(|l| l.sum || !l.path.contains("/overfoeringer/"))
        {
            assert!(
                xml.contains(&format!("orid=\"{}\"", l.orid_this)),
                "{} mangler",
                l.key
            );
        }
    }

    /// The validator itself must be seen to fail, or it proves nothing.
    #[test]
    fn the_validator_catches_a_wrong_orid_and_a_wrong_order() {
        let xml = render_sub_form(&sub_form()).unwrap();
        let wrong_orid = xml.replace(r#"orid="1340""#, r#"orid="1341""#);
        assert!(validate(&wrong_orid, SUB_SCHEMA).is_err());

        let swapped = xml
            .replace("<driftsresultat>", "<XX>")
            .replace("</driftsresultat>", "</XX>");
        let moved = std::panic::catch_unwind(|| validate(&swapped, SUB_SCHEMA));
        assert!(moved.is_err(), "et ukjent element ble godtatt");

        // Put the inntekt group before driftsresultat: out of sequence.
        let start = xml.find("      <driftsresultat>").unwrap();
        let end = xml.find("</driftsresultat>\n").unwrap() + "</driftsresultat>\n".len();
        let block = &xml[start..end];
        let without = xml.replacen(block, "", 1);
        let after_inntekt = without.find("</inntekt>\n").unwrap() + "</inntekt>\n".len();
        let reordered = format!(
            "{}{block}{}",
            &without[..after_inntekt],
            &without[after_inntekt..]
        );
        let out_of_order = std::panic::catch_unwind(|| validate(&reordered, SUB_SCHEMA));
        assert!(out_of_order.is_err(), "feil rekkefølge ble godtatt");

        let not_integer = xml.replace(">200000<", ">200000.5<");
        assert!(std::panic::catch_unwind(|| validate(&not_integer, SUB_SCHEMA)).is_err());
    }

    #[test]
    fn an_account_outside_the_plan_is_refused_not_dropped() {
        let (mut income, mut balance) = closed_year();
        income.push(line("8500", 5_00));
        balance.push(line("19A0", 5_00));
        let form = SubForm {
            this_year: Year::from_ledger(2026, &income, &balance, &NONE),
            last_year: None,
            employees_fte: None,
        };
        let obstacles = form.obstacles();
        assert!(
            obstacles.iter().any(|o| o.contains("Konto 8500")),
            "{obstacles:?}"
        );
        assert!(
            obstacles.iter().any(|o| o.contains("Konto 19A0")),
            "{obstacles:?}"
        );
        assert!(render_sub_form(&form).is_err());
    }

    /// NRS 8 § 5.3.1's own example, in thousands: result 30, 15 proposed,
    /// 70 additional and 10 extraordinary paid out, 65 drawn from annen
    /// egenkapital, which falls from 70 to 5.
    #[test]
    fn each_kind_of_dividend_has_its_own_line() {
        let income = vec![line("3000", -30_000_00), line("8800", 30_000_00)];
        let mut balance = income.clone();
        balance.extend([
            line("1920", 50_000_00),
            line("2000", -30_000_00),
            line("2050", -5_000_00),
            line("2800", -15_000_00),
        ]);
        let dividends = Dividends {
            ordinary_ore: 15_000_00,
            adjustment_ore: 0,
            additional_ore: 70_000_00,
            extraordinary_ore: 10_000_00,
            unregistered_ore: 0,
        };
        let year = Year::from_ledger(2026, &income, &balance, &dividends);
        assert!(year.obstacles.is_empty(), "{:?}", year.obstacles);
        for (key, kr) in [
            ("ordinaertUtbytte", 15_000),
            ("tilleggsutbytte", 70_000),
            ("ekstraordinaertUtbytte", 10_000),
            ("overfoeringTilFraAnnenEgenkapital", -65_000),
            ("overfoeringUdekketTap", 0),
            ("sumOverfoeringerOgDisponeringer", 30_000),
            ("annenEgenkapital", 5_000),
            ("utbytte", 15_000),
        ] {
            assert_eq!(year.get(key), kr, "{key}");
        }
        let xml = render_sub_form(&SubForm {
            this_year: year.clone(),
            last_year: Some(year),
            employees_fte: None,
        })
        .unwrap();
        validate(&xml, SUB_SCHEMA).unwrap_or_else(|e| panic!("{e}\n{xml}"));
        for orid in [6112, 9952, 38808, 38809, 38811, 38812] {
            assert!(xml.contains(&format!("orid=\"{orid}\"")), "{orid}: {xml}");
        }
    }

    /// Imported books allocate on NS 4102's group 89. They are read, not
    /// refused, and the received konsernbidrag is written without a sign.
    #[test]
    fn imported_allocation_accounts_land_on_their_lines() {
        let income = vec![
            line("3000", -100_00),
            line("8900", 10_00),
            line("8930", 20_00),
            line("8950", 5_00),
            line("8960", 65_00),
        ];
        let mut balance = income.clone();
        balance.extend([
            line("1920", 100_00),
            line("2000", -5_00),
            line("2040", -10_00),
            line("2050", -65_00),
            line("2920", -20_00),
        ]);
        let year = Year::from_ledger(2026, &income, &balance, &NONE);
        assert!(year.obstacles.is_empty(), "{:?}", year.obstacles);
        for (key, kr) in [
            ("aarsresultat", 100),
            ("overfoeringFond", 10),
            ("avgittKonsernbidrag", 20),
            ("mottattKonsernbidrag", 0),
            ("fondsemisjon", 5),
            ("overfoeringTilFraAnnenEgenkapital", 65),
            ("sumOverfoeringerOgDisponeringer", 100),
        ] {
            assert_eq!(year.get(key), kr, "{key}");
        }

        let income = vec![
            line("3000", -100_00),
            line("8930", -20_00),
            line("8960", 120_00),
        ];
        let mut balance = income.clone();
        balance.extend([line("1920", 120_00), line("2050", -120_00)]);
        let received = Year::from_ledger(2026, &income, &balance, &NONE);
        assert_eq!(received.get("mottattKonsernbidrag"), 20);
        assert_eq!(received.get("overfoeringTilFraAnnenEgenkapital"), 120);
        for y in [year, received] {
            let xml = render_sub_form(&SubForm {
                this_year: y,
                last_year: None,
                employees_fte: None,
            })
            .unwrap();
            validate(&xml, SUB_SCHEMA).unwrap_or_else(|e| panic!("{e}\n{xml}"));
        }
    }

    #[test]
    fn an_undisposed_result_is_an_obstacle() {
        let (mut income, mut balance) = closed_year();
        income.retain(|l| l.number != ALLOCATION_ACCOUNT);
        balance.retain(|l| l.number != ALLOCATION_ACCOUNT && l.number != "2050");
        let y = Year::from_ledger(2026, &income, &balance, &NONE);
        assert_eq!(y.obstacles.len(), 1, "{:?}", y.obstacles);
        assert!(y.obstacles[0].contains("78000 kr står udisponert"));
    }

    #[test]
    fn rounding_is_per_line_and_the_difference_is_reported() {
        // 0,50 + 0,50 + 0,50 kr of costs against 1,50 kr of bank: each
        // line rounds up to 1 kr, the balance to 2 kr.
        let income = vec![
            line("3000", -150),
            line("4300", 50),
            line("5000", 50),
            line("6300", 50),
            line(ALLOCATION_ACCOUNT, 0),
        ];
        let balance = vec![line("1920", 150), line("2000", -150)];
        let y = Year::from_ledger(2026, &income, &balance, &NONE);
        assert!(y.obstacles.is_empty(), "{:?}", y.obstacles);
        assert_eq!(y.get("salgsinntekt"), 2);
        assert_eq!(
            y.get("sumDriftskostnad"),
            3,
            "summen er summen av avrundede linjer"
        );
        assert_eq!(y.get("aarsresultat"), -1);
        assert_eq!(y.get("sumEiendeler"), y.get("sumEgenkapitalGjeld"));
        assert_eq!(y.rounding_kr, 0, "2 kr bank mot 2 kr aksjekapital");
    }

    #[test]
    fn the_rounding_difference_lands_in_annen_egenkapital() {
        let income = vec![];
        let balance = vec![line("1500", 50), line("1920", 50), line("2000", -100)];
        let y = Year::from_ledger(2026, &income, &balance, &NONE);
        assert_eq!(y.get("sumEiendeler"), 2);
        assert_eq!(y.rounding_kr, 1);
        assert_eq!(y.get("annenEgenkapital"), 1);
        assert_eq!(y.get("sumEgenkapitalGjeld"), 2);
    }

    #[test]
    fn a_ledger_that_does_not_balance_is_not_called_rounding() {
        let y = Year::from_ledger(
            2026,
            &[],
            &[line("1920", 500_00), line("2000", -100_00)],
            &NONE,
        );
        assert!(
            y.obstacles.iter().any(|o| o.contains("går ikke opp")),
            "{:?}",
            y.obstacles
        );
    }

    #[test]
    fn a_small_gap_is_not_called_rounding_either() {
        // 30 kr off with two lines: rounding can explain at most 1 kr.
        let y = Year::from_ledger(
            2026,
            &[],
            &[line("1920", 130_00), line("2000", -100_00)],
            &NONE,
        );
        assert!(
            y.obstacles.iter().any(|o| o.contains("går ikke opp")),
            "{:?}",
            y.obstacles
        );
        assert_eq!(y.rounding_kr, 0);
    }

    #[test]
    fn a_negative_annen_egenkapital_is_shown_as_udekket_tap() {
        let y = Year::from_ledger(
            2026,
            &[],
            &[
                line("1920", 10_000_00),
                line("2000", -30_000_00),
                line("2050", 20_000_00),
            ],
            &NONE,
        );
        assert_eq!(y.get("annenEgenkapital"), 0);
        assert_eq!(y.get("udekketTap"), -20_000);
        assert_eq!(y.get("sumEgenkapital"), 10_000);
    }

    #[test]
    fn the_main_form_validates() {
        let xml = render_main_form(&main_form()).unwrap();
        validate(&xml, MAIN_SCHEMA).unwrap_or_else(|e| panic!("{e}\n{xml}"));
        assert!(xml.contains("Testselskap &amp; Sønn AS"));
    }

    #[test]
    fn the_main_form_refuses_what_brreg_refuses() {
        let mut m = main_form();
        m.machine_note_code = "30".into();
        assert!(render_main_form(&m).is_err());
        let mut m = main_form();
        m.adopted_on = m.period_end;
        assert!(
            render_main_form(&m)
                .unwrap_err()
                .contains("etter regnskapsårets slutt")
        );
        let mut m = main_form();
        m.system_name = "Altinn".into();
        assert!(render_main_form(&m).is_err());
        let mut m = main_form();
        m.orgnumber = "12345678".into();
        assert!(render_main_form(&m).is_err());
    }

    #[test]
    fn the_employee_count_must_be_a_number() {
        let mut form = sub_form();
        form.employees_fte = Some("to".into());
        assert!(render_sub_form(&form).is_err());
        for (typed, written) in [("0", "0"), ("2,5", "2.5"), (" 12.75 ", "12.75")] {
            assert_eq!(fte_decimal(typed).as_deref(), Some(written), "{typed}");
        }
        // xs:decimal with fractionDigits 2 and totalDigits 9 (2027 XSD).
        for bad in ["1,255", "12345678", "1.", ",5", "-1", "1,5,0", ""] {
            assert_eq!(fte_decimal(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_rendering_is_deterministic() {
        assert_eq!(render_sub_form(&sub_form()), render_sub_form(&sub_form()));
    }
}
