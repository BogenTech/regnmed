# Betalingsliste og remittering (pain.001)

Issue #33. Vi leser bankens side (camt.053/CSV, docs/bank.md); dette
lukker sløyfen ut: åpne leverandørposter blir en betalingsliste, listen
blir en ISO 20022 pain.001-fil som lastes opp i enhver nettbank, og
utbetalingen bokføres med reskontro-lukking i én transaksjon.

## Kjøringens livsløp — bevis med enveis status

`payment_run` (migration 0029), håndhevet av trigger:

- **utkast → godkjent**: å lage listen og å godkjenne den for eksport
  er SEPARATE handlinger med hver sin audit-linje (created_by /
  approved_by). Med attestering aktiv (docs/attestering.md, #47) MÅ
  godkjenneren være en annen person enn oppretteren — kjøringen bærer
  `created_by_person` for nettopp det.
  Godkjenningen renderer pain.001-filen, lagrer den med SHA-256
  og fryser den — nedlastingen er alltid integritetssjekket.
- **godkjent → utbetalt**: «Registrer utbetalt» posterer ETT
  utbetalingsbilag (debet hver leverandørpost's konto med parten,
  kredit bank) og lukker hver posts reskontro-rest med en match-rad —
  alt i én transaksjon. Bankimportens debet kobler seg deretter mot
  det bilaget gjennom den ordinære motoren — sirkelen lukkes med
  maskineriet som allerede finnes.
- **utkast → annullert**: synlig historikk, aldri sletting. Godkjente
  kjøringer annulleres ikke — filen finnes; hva som skjedde i banken
  er et oppgjørsspørsmål.

Radene på kjøringen (`payment_run_item`) er en KOPI av kreditordata
ved opprettelsen (navn, kontonummer, KID/melding) — filen kan
reproduseres fra radene for alltid, uansett hva partsregisteret sier
senere. Beløp valideres mot postens ÅPNE rest (beregnet, aldri
lagret); KID valideres MOD10/MOD11.

## Kontonummer

`party.bank_account` (og selskapets eget, fra Firmaopplysninger) er
redigerbar kontaktinfo, MOD11-validert før lagring
(`regnmed-core::pain001::is_valid_account_number` — samme sykliske vekter
som KID MOD11; punktum og mellomrom normaliseres bort). En post hvis
leverandør mangler gyldig kontonummer avvises høyt ved
listeopprettelse — og flagges i portalens betalbare liste.

## Utlegg til ansatte

Godkjente utlegg (kvitteringer) står i samme liste som
leverandørpostene (docs/utlegg.md «Utbetaling», migrasjon 0086). En
rad i `payment_run_item` gjelder enten en leverandørpost (`entry_id`)
eller et utleggskrav (`expense_id`) — check-constrainten tillater
aldri begge eller ingen. For et krav:

- kontonummeret er den ansattes i ansattregisteret (koblet via
  portalbrukeren); uten det avvises kravet ved listeopprettelse og
  flagges i listen med lenke til Lønn;
- kravet betales i sin helhet — oppgjøret setter det `utbetalt`;
- listeopprettelsen låser kravet og leser statusen på nytt i sin egen
  transaksjon, og `pay` sjekker listene etter samme lås — så et krav
  kan ikke både betales manuelt og havne i betalingsfilen;
- oppgjøret debiterer mellomregningen godkjenningen krediterte (uten
  part og uten reskontromatch) og setter kravet `utbetalt` med
  utbetalingsbilaget i samme transaksjon. Er kravet betalt på annen
  måte i mellomtiden, feiler oppgjøret i stedet for å betale to ganger.

Kjøregodtgjørelse er ikke en egen rad: den utbetales med lønnen, som
trekker skatt og melder den i a-meldingen, og er med i nettolønnen under.

## Nettolønn

Når en lønnskjøring er bokført, står nettolønnen til hver ansatt i samme
liste (migrasjon 0159). En rad i `payment_run_item` gjelder nå nøyaktig én
av tre: leverandørpost, utleggskrav eller linjen til én ansatt i en
lønnskjøring (`payroll_line_id`). For nettolønn:

- **Beløpet beregnes, lagres aldri:** nettolønnen for måneden, minus det
  betalingslister alt har betalt den ansatte for samme måned.
- **Kontonummeret** er den ansattes i ansattregisteret:
  `PUT /companies/{id}/employees/{eid}/bank-account` (`LONN_SKRIV`). Det
  kontrolleres (MOD11) før lagring, og hver endring føres i
  `employee_bank_account_change` med gammelt og nytt nummer, hvem og når —
  innsettings-bart. En agent kan ikke endre det: et forfalsket «nytt
  kontonummer» på e-post er den vanligste måten å stjele lønn på. En liste
  som alt er laget, beholder nummeret den ble laget med.
- Lønnen betales i sin helhet, står bare én gang i en liste og kan bare
  være i én åpen liste.
- **Konto 2930 setter grensen.** Listen kan ikke betale ut mer nettolønn
  enn 2930 Skyldig lønn viser. Lønn betalt utenom listen (i nettbanken og
  ført mot 2930) kan derfor ikke betales en gang til. 2930 dekker de
  nyeste kjøringene først: en eldre kjøring den ikke lenger dekker, er
  betalt og vises ikke. Er bare noen i en kjøring betalt utenom, vises
  alle, men listen avvises til de betalte er tatt bort.
- **Oppgjøret** debiterer 2930 med ÉN linje for all lønn i listen, uten
  navn. Hovedboken kan leses av flere enn dem som skal se lønn.
- **Hvem ser hva:** radene, betalingsfilen, og det å lage og godkjenne en
  liste med lønn krever `LONN_LES` i tillegg til betalingsrettigheten.
  Uten den er radene borte og resten svarer 403. Listeoversikten viser sum
  og antall til alle med `BETALING_LES`, og at listen har lønn
  (`has_salaries`).
- **En agent kan ikke godkjenne** en liste med lønn, som for utlegg.

**En rettet lønnskjøring** (docs/lonn.md «Rette en lønnskjøring»):

- Ligger lønnen i et utkast, avvises tilbakeføringen til utkastet er
  annullert.
- Er listen godkjent, kan filen alt være i banken. Tilbakeføringen går
  igjennom, men den nye lønnen kan først betales når listen er registrert
  som betalt. Da gjenstår bare forskjellen.
- Er den ansatte betalt for mye, er det ingenting å betale, og 2930 viser
  beløpet som til gode. Før det på en fordring (for eksempel 1570) før
  neste lønn betales. Ellers viser 2930 mindre enn det som skal betales
  ut, og listen avvises.

## Forfall og KID på leverandørposter

En leverandørfaktura bokføres fra innboksen som et ordinært bilag. Dens
forfallsdato og KID ble lest (EHF, bilagstolkning) og så glemt, så
betalingslisten betalte uten KID — leverandøren måtte avstemme for
hånd — og ingenting kunne si hva som forfaller når.

De ligger nå i `payable_terms` (migrasjon 0082) ved siden av
leverandørposten: **opplysninger lest av leverandørens dokument, ikke
regnskapsinnhold**. Hasjkjeden og `entry`-radene røres ikke.

- **Ved bokføring:** `POST …/inbox/{doc}/bokfor` tar `due_date` og `kid`
  og skriver dem i SAMME transaksjon som bilaget, på hver
  leverandørlinje i bilaget. Et bilag uten leverandørlinje avvises
  med opplysningene — de ville blitt lagret og aldri lest — og
  ingenting bokføres.
- **Rette eller føre senere:** `POST …/reskontro/entries/{entry}/terms`
  (`RESKONTRO_SKRIV`) for en post bokført før dette fantes, eller en
  skrivefeil. KID kontrolleres (MOD10/MOD11) før noe lagres.
- **Innsetting, aldri endring:** en retting er en NY rad; den nyeste
  gjelder, og de tidligere står igjen som sporet av hvem som sa hva,
  når. Databasen nekter UPDATE, DELETE og TRUNCATE på tabellen uansett
  rolle (trigger), og appens rolle har bare SELECT og INSERT.
- **Betalingslisten** bruker postens KID når listen ikke oppgir en
  selv. De betalbare postene sorteres med det som forfaller først.
- **Forfalt** for en leverandør (`overdue_ore` i partslisten) er det
  som står igjen på poster med passert forfallsdato. En post uten
  forfallsdato regnes aldri som forfalt: systemet gjetter ikke en
  betalingsbetingelse.

## pain.001-filen

`regnmed-core::pain001`: hand-rolled deterministisk XML
(CustomerCreditTransferInitiation, pain.001.001.03 — versjonen norske
banker tar imot), validert mot det offisielle skjemaet (vendored i
docs/pain001/) i tester og CI. KID rir som strukturert
kreditorreferanse (SCOR); fri melding som ustrukturert. Beløp er
heltall øre frem til den avsluttende to-desimalsformatteringen;
EndToEndId per linje er kjøringsradens id, så kontoutskriftens debet
kan spores tilbake til posten den betalte.

Scope (v1): innenlands NOK til norske kontonumre (BBAN).
Utland/IBAN + BIC, filutvekslingsavtaler og direkte bankinnsending
(PSD2) er senere tiere — samme fil.

## Endpoints

- `GET  /companies/{id}/payments/payable` — åpne leverandørposter m/
  kontonummerstatus, «i kjøring»-flagg, `due_date` og `kid`, det som
  forfaller først øverst; deretter godkjente utlegg (`expense_id`) og
  nettolønn (`payroll_line_id`, bare med `LONN_LES`)
- `POST /companies/{id}/reskontro/entries/{entry}/terms` — før eller
  rett forfall og KID på en leverandørpost (ny rad, nyeste gjelder)
- `GET/POST /companies/{id}/payments/runs`
- `POST /companies/{id}/payments/runs/{rid}/approve` → fil + hash
- `GET  /companies/{id}/payments/runs/{rid}/file` (hash-sjekket)
- `POST /companies/{id}/payments/runs/{rid}/settle` — bilag + matcher
- `POST /companies/{id}/payments/runs/{rid}/cancel` — utkast only

Lesing er åpen for alle tilgangsnivåer; alt annet krever bokforing.
Portal: Bank → Betalinger (`#/c/{id}/bank/betalinger`). Lister i
arbeid står øverst med neste steg i klartekst (venter på godkjenning,
godkjent og klar for nettbanken), og hvert enveis steg bekreftes med
beløp og konsekvens: godkjenn (filen lages og kan ikke endres), last
ned betalingsfilen, registrer betalt (dato og bankkonto; postene
lukkes), annuller. «Å betale» viser postene med forfall og KID,
velges enkeltvis, «Velg forfalte», «Velg lønn» (setter også
betalingsdatoen til utbetalingsdatoen) eller «Velg alle», med løpende sum
og betalingsdato før listen lages. Poster uten kontonummer kan ikke
velges og peker til Leverandører. Knappene følger rettighetene
(`BETALING_OPPRETT`/`GODKJENN`/`OPPGJOR`).
Leverandørsiden under Leverandører viser skyldig og forfalt, de åpne
postene med forfall og KID, og legger valgte poster i en betalingsliste
som så godkjennes av en annen under Bank; kontonummeret settes der.

## Where it is tested

- `regnmed-core/src/pain001.rs` — kontonummer MOD11 (normalisering,
  feil kontrollsiffer), deterministisk rendering (KID/melding,
  escaping, CtrlSum), XSD-validering mot vendored skjema.
- `crates/regnmed-api/tests/grupper/payments.rs` — end to end: betalbare
  poster m/ manglende-konto-flagg, avvist liste uten konto, kopierte
  kreditordata, fil KUN etter separat godkjenning (KID som SCOR,
  normalisert kontonummer, CtrlSum, XSD-gyldig med de id-ene banken får),
  DB-immutabilitet for kjøring og
  rader, oppgjør som lukker reskontroen eksakt i én transaksjon,
  annullering avvist etter utbetaling, kjedeverifikasjon. Forfall og
  KID: en forfallsdato setter posten først i listen og gjør leverandøren
  forfalt med akkurat den posten, ugyldig KID og fremmed post avvises,
  en post med lagret KID betales MED den (nyeste rad gjelder, rettingen
  står igjen), og tabellen nekter UPDATE i databasen.
- `crates/regnmed-api/tests/grupper/payments.rs::receipt_claims_are_paid_from_the_payment_list`
  — utlegg til ansatte: se docs/utlegg.md.
- `crates/regnmed-db/tests/payroll.rs::net_pay_is_paid_from_the_payment_list_once`
  — nettolønn: hel, én gang, uten navn i hovedboken, bare forskjellen etter
  en rettet kjøring, og aldri mer enn 2930 viser.
- `crates/regnmed-api/tests/grupper/payments.rs::salaries_in_the_payment_list_need_access_to_payroll`
  — betalingsrettigheter alene viser verken rader eller fil og kan ikke
  lage eller godkjenne listen, og en agent kan verken godkjenne den eller
  endre kontonummeret. Endringen av kontonummeret logges.
- `crates/regnmed-api/tests/grupper/innboks.rs` — forfall og KID på et
  bilag uten leverandørlinje avvises, og dokumentet står fortsatt som
  ubehandlet.
