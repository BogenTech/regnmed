# Betalingsoppfølging (purring)

Payment follow-up built on reskontro's åpne poster: overdue invoices
are always **computed** from `due_date` + reskontro remaining — never
stored state — and only the purreskritt themselves are rows.
Everything regelverksstyrt comes from the satsregister
(docs/regelverk.md); the rules are applied purely in
`regnmed-core::reminders`.

regnmed stops at inkassovarselet: inkasso is bevillingspliktig
(inkassoloven) and is handed off, stated in the document itself.
Sending a purring is an explicit human action — the system suggests and
computes, a person clicks — with ONE exception that a company must turn on
itself: [automatisk purring](#automatisk-purring-68).

## Guarantees

- **Gebyr og rente er bilag, aldri sidestilte gebyrer.** When a skritt
  demands purregebyr and/or forsinkelsesrente, one voucher posts in the
  same transaction as the skritt is recorded (debit the reskontro
  receivable *with the customer* — the krav becomes an åpen post on the
  same reskontro; credit income accounts, default 3950/8050, no VAT —
  utenfor mva-loven). A failed posting leaves no skritt (the
  bilagsinnboks pattern). The original invoice's remaining is untouched
  until payment.
- **Forsinkelsesrente per forsinkelsesrenteloven §2**: runs from the day
  after forfall, actual days / 365, **segmented across the halvårlige
  satser** in the satsregister — each period rounded half away from
  zero, so the spesifikasjon in the document sums exactly to the total.
  A day without a covering sats fails loudly; rates are never guessed.
- **Hver dag rentebelegges én gang.** Et skritt med rente krever renten fra
  dagen etter forfall, eller fra dagen etter det forrige skrittet som krevde
  rente. Den tidligere renten er alt bokført som en egen åpen post.
- **Renten følger det som faktisk var ubetalt.** En innbetaling etter forfall
  bærer rente til dagen den kom, og resten til dagen for kravet. Dokumentet
  viser hvilket beløp hver renteperiode er regnet av.
- **Rente kan kreves etter at fakturaen er betalt** (`rentekrav`, migrasjon
  0161). Kravet gjelder dagene som ikke alt er krevd i et skritt, har aldri
  gebyr og står utenfor purretrappen: det hindrer ikke et senere skritt og
  teller ikke som purring når et krav tapsføres. Bare penger inn (en
  innbetaling bokført mot 19xx eller 1570) regnes som sen betaling. En
  kreditnota, et tap eller et avstemmingsavvik gir aldri rente. Kravet
  avvises når fakturaen ikke er gjort opp, når den ble betalt innen forfall,
  og når alt er krevd og betalt. Et menneske sender det alltid: regnmed
  foreslår det ikke av seg selv.
- **Brevet oppgir alt som skyldes.** Gebyr og rente fra tidligere skritt som
  ikke er betalt, står på en egen linje («Tidligere krevd gebyr og rente») og
  er med i «Å betale». Beløpet beregnes av den åpne resten på de postene.
- **Inntektskontoene opprettes ved behov.** Mangler selskapet 3950 eller
  8050, legges kontoen til i samme transaksjon som bilaget. En deaktivert
  konto blir ikke aktivert igjen, og skrittet nektes.
- **Purregebyr per inkassoforskriften §1-2**: earliest 14 days after
  forfall, capped at `purregebyr_maks` (or `standardkompensasjon` for
  næringsdrivende skyldnere, forsinkelsesrenteloven §3a) valid on the
  sending date, at most two gebyrbelagte skritt per krav. A
  betalingspåminnelse is gebyrfri by definition.
- **Inkassovarsel per inkassoloven §9**: minimum 14 days
  betalingsfrist, enforced; the document carries the lovtekst and the
  hand-off statement.
- **Språket følger fakturaen (#92)**: en purring på en engelsk faktura
  skrives på engelsk, men inkassovarselets tekst etter inkassoloven §9
  gis alltid på norsk — på et engelsk dokument innledet av én engelsk
  setning som sier det. Lovhenvisningene oversettes aldri
  (docs/faktura.md «Dokumentspråk»).
- **Purretrappen er enveis**: betalingspåminnelse → purring →
  inkassovarsel; a milder skritt after a stronger one is rejected.
- **Ett skritt om gangen per faktura**: reglene sjekkes mot historikken, og
  historikken telles på nytt under en lås på fakturaen i samme transaksjon
  som skrittet registreres. To samtidige registreringer (et dobbeltklikk,
  eller et menneske og den daglige kjøringen) blir ett skritt og ett gebyr.
- **The history is evidence**: `invoice_reminder` (migration 0017) is
  insert-only (append-only triggers + INSERT/SELECT-only grants), and
  the **rendered document is stored at registration** — the krav is
  reproducible byte for byte forever, however satser change later.
  Rendering is deterministic (`render_document`), same doctrine as the
  verifikasjonsrapport.
- **KID follows the invoice**: the krav carries the original invoice's
  KID, so an OCR payment still resolves the right invoice.

## Aldersfordeling

`GET …/invoices/overdue` buckets forfalte fakturaer 1–14 / 15–30 / 30+
days (kreditnotaer never count), with each invoice's last skritt. The
portal shows the buckets in the Faktura section and a Forfalt stat on
Oversikt.

## Betalt for sent

`GET …/invoices/paid-late` viser fakturaer som er gjort opp, der noe ble betalt
etter forfall og renten ikke er krevd. Beløpet regnes av den samme spørringen
og de samme reglene som selve kravet, så listen viser aldri mer enn et
`rentekrav` ville gitt. Dekker ikke satsregisteret dagene, står fakturaen der
uten beløp. Portalen viser listen under Faktura → Betalt. Den er bare en
arbeidsliste: et menneske lager hvert krav.

## Automatisk purring (#68)

Regelen i regnmed er at utsendelse er en uttrykkelig menneskelig handling.
Dette er det bevisste unntaket for kundenes egne fakturaer: en purring er
det samme brevet hver gang, reglene for når det kan sendes står i loven og
i satsregisteret, og det som stopper små selskaper er at ingen husker å
trykke. Unntaket er derfor lov bare når alt dette holder:

- **Av til en administrator slår det på.** `reminder_policy` (migrasjon
  0133) er innsettings-bar, nyeste rad gjelder, så det er alltid synlig hvem
  som slapp maskinen til, når og med hvilke grenser. Det krever
  `SELSKAP_ADMIN`, som ikke kan delegeres til en maskin: en agent kan ikke
  slå på utsendelse til kundene. Før det slås på viser portalen hvilke
  purringer som går ut ved første kjøring (`?preview=true`, skriver
  ingenting).
- **Selskapet velger trappen.** Dager etter forfall per steg, og et steg kan
  utelates. Purring tidligst 14 dager etter forfall (inkassoforskriften
  §1-2), og hvert steg må komme senere enn det forrige.
- **Neste steg venter på fristen forrige steg ga** (14 dager). En faktura
  som var gammel da automatikken ble slått på, får det mildeste steget
  først, ikke tre brev på tre dager.
- **Gebyret er `purregebyr_maks` på sendedatoen**, aldri
  standardkompensasjon, og rente kreves ikke. Begge deler er valg et
  menneske kan ta i skjemaet.

**Dette sender maskinen aldri selv.** Skrittet står i listen «Venter på
deg» med grunnen, og et menneske tar det fra fakturaen som før:

| Grunn | Hvorfor |
| --- | --- |
| Inkassovarsel | Rettslig skritt med lovpålagt tekst (inkassoloven §9). Det finnes ingen innstilling som åpner for det |
| Utestående over beløpsgrensen | Selskapets egen grense, påkrevd |
| Unntatt faktura | Et menneske har tatt den ut med en begrunnelse (`reminder_pause`, innsettings-bar). Et krav kunden bestrider med rimelig grunn skal ikke få gebyr |
| Utestående ikke større enn `purregebyr_maks` | Et gebyr på 38 kr for en rest på 1 kr er ikke et krav noen vil stå for. Ofte er resten en avrunding eller et bankgebyr |
| Faktura i valuta | Banken mottar kroner til en annen kurs enn fakturaen ble bokført på, så beløpene stemmer ikke overens, og purringen oppgir kravet i kroner |
| Mulig innbetaling | Kunden har en åpen kreditpost, en importert OCR-betaling på fakturaen er ikke bokført ennå, eller det finnes en uavstemt innbetaling i banken med fakturaens KID (uansett beløp) eller på nøyaktig det utestående beløpet |
| Bankdata eldre enn tre dager, eller ingen | Da vet ikke regnmed om kunden har betalt. Er kontoen på fakturaen koblet til banken, er det den som teller; ellers den ferskeste bankkontoen, men aldri 1950 (skattetrekk) |
| Fakturaen er ikke sendt fra regnmed | Samme regel som for abonnementsfakturaene: ingen purring på noe kunden kanskje aldri fikk |
| Forrige purring er ikke sendt | Som over |
| Kunden mangler e-postadresse | Purringer går bare på e-post |

Listen **beregnes** hver gang, både for portalen og for kjøringen
(`regnmed-db::auto_reminders::due`), så det portalen viser er det kjøringen
gjør.

**Kjøringen** er en tidsplanlagt jobb (`reminder_run`, docs/jobs.md), én
gang i døgnet mellom 07:00 og 09:59, fem timer etter selskapets nattlige
bankhenting. Skrittet registreres og gebyret bokføres i én transaksjon,
som for hånd, og deretter legges e-posten i køen. Purringens id er
utsendelsens id. Feiler e-posten, sender neste kjøring den samme purringen,
aldri et nytt steg eller et nytt gebyr; er det gått mer enn tre dager, tar
et menneske over, fordi fristen i brevet er for nær. Én faktura som feiler
stopper ikke de andre. Utfallet (sendt, ventende, feilet med grunn) står på
jobbraden, som er kjøreloggen, og `invoice_reminder.policy_id` sier hvilken
regel en automatisk purring ble sendt under.

Driftsselskapets abonnementsfakturaer er holdt utenfor: de har sin egen
trapp (docs/abonnement.md §5.3).

**Kjente grenser:** en uavstemt banklinje uten KID og med et annet beløp
enn det utestående holder ikke purringen tilbake: ingenting sier da hvem
den er fra. regnmed får ikke vite at en e-post ble avvist hos mottakeren.
Helger og helligdager er ikke unntatt.

## Web API (mutations require bokforing)

| Endpoint | Purpose |
| --- | --- |
| `GET /companies/{id}/invoices/overdue` | forfalte with buckets + siste skritt |
| `GET /companies/{id}/invoices/paid-late` | betalt for sent, med renten som ikke er krevd |
| `GET /companies/{id}/invoices/{iid}/reminders` | insert-only history |
| `POST /companies/{id}/invoices/{iid}/reminders` | register a skritt (steg: `paminnelse`, `purring`, `inkassovarsel` eller `rentekrav`; frist_date, gebyr_ore?, med_rente?, naeringsdrivende?; accounts overridable). `?preview=true` computes gebyrtak, rente and document without writing |
| `GET /companies/{id}/invoices/{iid}/reminders/{rid}?format=tekst` | the stored document |
| `…?format=pdf` | the stored document rendered deterministically to PDF (Courier, docs/faktura.md) |

| `GET /companies/{id}/reminders/automatic` | regelen, skrittene som er forfalt i dag med det som holder dem tilbake, neste og forrige kjøring |
| `PUT /companies/{id}/reminders/automatic` | ny regel (`SELSKAP_ADMIN`); `?preview=true` viser hva den ville gjort i dag og skriver ingenting |
| `POST /companies/{id}/invoices/{iid}/reminders/pause` | ta én faktura ut av automatikken (`note` påkrevd), eller inn igjen |

## Utsendelse

Purringer og inkassovarsler sendes per e-post som PDF over the shared
mail rail (`POST …/reminders/{rid}/send`, portal "send" i historikken)
— same recipient/reply-to/logg rules as invoices (docs/faktura.md).

## Not yet (deliberate)
- Rentekrav for flere fakturaer på én gang. Kravet lages fra den enkelte
  fakturaen.
- Foreldelse. Listen over fakturaer betalt for sent har ingen aldersgrense.
- Rente av en innbetaling som er bokført mot andre kontoer enn 19xx og 1570.

## Where it is tested

- `regnmed-core/src/reminders.rs` — pinned rente across a satsskifte
  (10 000 kr, 15+15 days → 51,37 + 50,34 kr), no rente t.o.m. forfall,
  loud failure without sats coverage, the full stegregel matrix (14-day
  rules, gebyrtak, maks to gebyr, enveis trapp), voucher balance,
  deterministic rendering incl. the inkassovarsel lovtekst.
- `regnmed-api/tests/grupper/reminders.rs` (real Postgres, also CI) — the loop
  over HTTP: aldersfordeling buckets, gebyrfri påminnelse posts
  nothing, purring with gebyr + rente posts one voucher and the chain
  verifies, gebyr over maks / short inkassovarsel-frist / steg tilbake
  rejected, history immutable (UPDATE rejected by trigger). I et
  nyopprettet selskap uten 3950 og 8050: to skritt med rente krever hver dag
  én gang, og det andre brevet tar med det første kravet til det er betalt
  (alle tre sett feile). Rente etter betaling: en delbetaling og resten bærer
  rente til hver sin dag, dager et skritt alt har krevd er ikke med, og en
  ubetalt, en kreditert og en faktura betalt i tide avvises. Listen over
  fakturaer betalt for sent viser samme beløp som kravet og er tom etterpå.
- `regnmed-api/tests/grupper/auto_reminders.rs` — automatikken på flyttet
  klokke: av som standard, hvert steg én gang, gebyret bokført, stopp før
  inkassovarselet, hver grunn i tabellen over, omsending uten nytt gebyr,
  to samtidige registreringer blir én, og bare en administrator kan slå den
  på. Beløpsgrensen, bankdata-regelen, inkassovarsel-sperren, låsen,
  småbeløp, valuta og alle tegnene på en mulig innbetaling er sett feile
  uten vakten.
