# Marketplace: onboarding from the official registries

The marketplace's trust starts at onboarding: **names and facts come
from the registries, never from user input**, and firms may only offer
services after their autorisasjon is verified.

## The registration flow (#77)

Two fundamentally different paths lead into the system, and the portal
routes the first-time user **before** asking for anything (badge cards
on the Companies view; existing users reach the same flow via
"Registrer nytt selskap eller byrå"):

1. **Egen virksomhet** → company onboarding below. 30-day prøvetid,
   then abonnement (docs/abonnement.md).
2. **Regnskapsfører eller revisor** → firm verification below. **Free
   for the byrå** — all billing is per company; firms have no billing
   tables at all. Clients each carry their own prøvetid/abonnement.
3. **Jeg er invitert** → nothing to create: invitations are redeemed
   automatically by `/me` at login (docs/auth.md §7). The portal shows
   which address the invitation must be sent to, offers a re-check, and
   surfaces `nye_tilganger` when the redemption happens.

Both creating paths share the registry preview, and its autorisasjon
flags steer the routing **both ways as suggestions, never decisions**:
an orgnr with active autorisasjon looked up under "egen virksomhet"
gets a "register as byrå instead?" hint (a byrå may legitimately also
keep its own books as a company), and an orgnr without autorisasjon
under the byrå path is told why firm registration is impossible and
offered the company path. Slettet/konkurs blocks both paths — also
enforced server-side on both endpoints, not just for companies.

Connecting further users to a created company (lønnsmottakere,
økonomiansvarlig, …) is #79; the byrå's own employees are #78.

## Company onboarding (Enhetsregisteret)

`POST /companies {orgnr}` (portal: "Nytt selskap fra Enhetsregisteret"):

1. Orgnr is checksum-validated (MOD11, `regnmed-core::orgnumber`) before any
   lookup.
2. Facts are fetched from BRREG's open API (`regnmed-gov::brreg`;
   `BRREG_API_URL` overrides for tests/mirrors). Enheter that are
   **slettet, konkurs, under avvikling or under tvangsavvikling** are
   refused — the last two are not bankruptcy, so the konkurs check
   alone missed them.
3. The company is created with the **registry name**, the onboarding
   person becomes admin, and a starter NS 4102 kontoplan (17 accounts,
   payroll included — docs/lonn.md) is seeded with 1500/2400 flagged as kunde-/leverandør-reskontro —
   invoice-ready from the first minute. An orgnr can only be onboarded
   once.

### What else is taken from the register

The principle is that regnmed should not ask the user to type what
Enhetsregisteret already knows, and should not *derive* what it can
*read*:

| Felt | Brukes til |
| --- | --- |
| `forretningsadresse` → `company.address` | påkrevd på salgsdokumentet (§5-1-2) — utstedelse nekter uten |
| `organisasjonsform` → `company.orgform` | firmaopplysninger |
| `epostadresse` → `company.email` | svaradresse på utsendelser |
| `registrertIMvaregisteret` / `-IForetaksregisteret` **med registreringsdato** | påtegningene «MVA»/«Foretaksregisteret», som daterte rader |
| `naeringskode1` → `company.naeringskode` | næringsspesifikasjonen (#11); ingen konsument ennå |
| `kapital` → `aksjekapital_ore`, `antall_aksjer` | kontrolltall for aksjeeierboken (#43); bokføres aldri |

**Registreringsdatoene er poenget, ikke flaggene.** De to registrene har
uavhengige datoer — Equinor kom i Foretaksregisteret i 1988 og i
Merverdiavgiftsregisteret i 1989 — så onboarding skriver ÉN RAD PER
ENDRING (`BrregEnhet::registreringstidslinje`), ikke én rad datert i dag.
Et dokument datert mellom dem bærer da nøyaktig de påtegningene som
gjaldt. Uten dette ville et selskap som registrerte seg for mva i 2019
og onboardes nå, mangle «MVA» på all importert historikk. Mva-datoen leses
fra `registreringsdatoMerverdiavgiftsregisteret`, og ellers fra
`registreringsdatoMerverdiavgiftsregisteretEnhetsregisteret`, som er den
eneste BRREGs testregister har.

Aksjekapitalen kommer som et JSON-**tall** og parses desimalt til øre
(samme parser som valutakursene) — ingen float rører penger. Kapital i
annen valuta enn NOK lagres ikke i stedet for å regnes om.

`GET /registry/enheter/{orgnr}` previews the facts (incl. autorisasjon
flags) before anything is created. Et gyldig nummer registeret ikke kjenner,
gir 400 med forklaringen på norsk, ikke en naken 404: portalen viser den.

## Firm verification (Finanstilsynets register)

`POST /firms {orgnr, kind}` (portal: the byrå path of the registration
flow) creates a regnskapsfører-/revisorfirma **only** when the orgnr
holds an active autorisasjon of that kind:

- Slettede and konkurs-registrerte enheter are refused before the
  autorisasjon gate — same registry-facts rule as companies.
- The check **fails closed**: unconfigured or unreachable register, or
  unknown orgnr, all mean "not verified" — nobody becomes a firm because
  a lookup happened to break.
- The verification moment and source are recorded on the firm
  (`autorisasjon_verified_at`, `autorisasjon_ref`) — audit trail for the
  directory (#23) and for revisjon.

**Registeret**: `regnmed-gov::finanstilsynet` bruker Finanstilsynets åpne
API, `FINANSTILSYNET_API_URL=https://api.finanstilsynet.no/registry/v2`
(OpenAPI: `/registry/swagger/v2/swagger.json`, ingen nøkkel, 1 000 kall per
minutt per IP, svar kan være opptil én time gamle). Oppslaget er
`GET /legal-entities/search?query={orgnr}`, der bare treff med nøyaktig samme
orgnr teller, og deretter `GET /legal-entities?ids=…` for lisensene.

| `kind` | Teller for foretak | Teller for enkeltpersonforetak |
| --- | --- | --- |
| `regnskap` | `REGS`, `REGNSN` | `REGP` |
| `revisjon` | `REVS` | `REVP` |

Et foretak må selv stå som lisenshaver (`serviceProviderType = Licensed`). Et
enkeltpersonforetak står oppført med innehaverens personlige lisens
(`SoleProprietorship`). Agenter og filialer av en lisenshaver teller ikke,
heller ikke `REVTHIRD`. Registeret viser gjeldende lisenser og har ikke noe
aktiv-felt. Hvor ofte en lisens skal kontrolleres på nytt etter at byrået er
registrert, er ikke avgjort.

**Testmiljøet** bruker det ekte registeret, fordi Finanstilsynet ikke har noe
testregister. Tenors syntetiske selskaper står ikke der, så de får alltid
«ikke autorisert», og ekte byråer finnes ikke i Brønnøysunds testregister. Et
vellykket byråoppslag gjennom hele flyten kan derfor ikke kjøres i test.
Tilkoblingen bevises med
`cargo nextest run -p regnmed-gov --run-ignored only finanstilsynet`, som går
mot det ekte registeret, og flyten dekkes av integrasjonstesten.

## Firm membership (byråmedlemmer, #78)

A firm member reaches **the firm's clients** through the engagements
(the access model resolves `firm_member → engagement → company` live):
all of them, or the ones an admin chose. Letting someone into the byrå
is letting them into client books. That shapes every rule here:

- **First come, first served — then the gate closes.** Registration
  (`POST /firms`) refuses an orgnr that is already a firm; it used to be
  idempotent, which silently made the second registrant a co-admin of
  the existing byrå. Everyone after the founder enters by invitation
  from a firm admin. (Companies have always worked this way: an orgnr
  onboards once.)
- **Invitations mirror the company discipline** (migration 0046 ≈ 0037):
  addressed to an e-mail address, redeemed by `/me` at login, the
  response never reveals whether the address already has a user, one
  open invitation per firm/address, the mail (same rail, same
  `utsendelse` log) carries no secret token. An existing membership is
  never silently upgraded by a redemption.
- **Roles**: `admin` runs the byrå (members, invitations, engagement
  decisions), `ansatt` works in it (sees requests and clients, decides
  nothing). Engagement decisions are admin-only — accepting an oppdrag
  commits the firm to a client. Everything administrative answers 404,
  not 403, to non-admins.
- **The firm can never lose its last active admin** — demotion and
  deactivation check inside the transaction, after locking the member
  rows (two concurrent demotions must not both see "there is another
  admin"). Memberships are deactivated, never deleted.
- **`firm_member_change` is the insert-only trail** of who let whom in
  (`registrering`/`invitasjon`/`admin`), the question a revisor asks.

### Klienter per ansatt (migrasjon 0160)

En ansatt arbeider med **alle** byråets klienter eller **bare de en
administrator velger**. Valget står i `firm_member.client_ids`: `null` er
alle, også dem som kommer senere; en liste er bare dem, så en ny klient
er lukket for den ansatte til noen legger den til. Eksisterende
medlemmer beholder alle.

- **Regelen står ett sted:** visningen `firm_member_engagement` i
  databasen, og `firm_client_access` som er den samme for oppdrag som
  gjelder i dag. Tilgangsoppslaget, klientens egen medlemsliste, byråets
  klientliste, arbeidskøen, fakturaoversikten, meldinger, gruppene og
  valget av Altinn-vei leser derfra. En ny vei fra byrå til klient skal
  også gjøre det.
- **En administrator når alltid alle**, og kan ikke begrenses. Får en
  begrenset ansatt rollen, spør portalen først. Tas rollen bort igjen,
  gjelder den gamle listen.
- **Fra første innlogging:** invitasjonen bærer valget, så ingen er inne
  hos alle klientene fram til noen husker å begrense dem.
- **Virker straks,** begge veier, siden tilgangen løses ved hvert kall.
  En personlig agent følger personen den handler for.
- **Kontaktpersonen for en klient** må arbeide med klienten. Mister
  kontakten klienten, er byråets administratorer kontakt igjen.
- **Sporet:** `firm_member_change` får en `klienter_endret`-rad med
  listen før og etter og hvem som endret den.
- Et selskap som ikke er klient, kan ikke velges. Avsluttes et oppdrag og
  det samme selskapet senere kommer tilbake, når de som sto på listen,
  det igjen.
- **Dette skjules ikke:** byråets forespørsler og klientinvitasjoner,
  med navn, organisasjonsnummer, melding og kontaktens e-postadresse.
  De kan alle i byrået se. Ingenting fra regnskapet står der.

Endpoints: `GET/PUT/DELETE /firms/{fid}/access…`,
`PUT /firms/{fid}/access/{person_id}/clients`
(`{alle_klienter, klienter}`),
`GET/POST/DELETE /firms/{fid}/invitations…` (+ `/resend`). Portal: the
Medlemmer card in the Byrå view, visible to admins.

## The engagement flow (oppdrag)

The loop that makes it a marketplace (`docs/portal.md`: Oppdrag section
+ Byrå view):

1. **Directory** (`GET /directory/firms`): only firms with verified
   autorisasjon are listed, with an honest size signal (active client
   count).
2. **Request** (`POST /companies/{id}/engagement-requests`): requires
   company **admin**; one pending request per firm/company/kind (unique
   partial index); refused when an active engagement already exists. The
   kind is the firm's kind — requests are an audit trail, never edited
   beyond their one decision.
3. **Decision** (`POST /firms/{fid}/requests/{rid}/decision`): firm
   members only. Accepting opens the engagement in the same transaction
   as the status flip — the accountant's access exists on their next
   request, no re-login (the authorization model resolves engagements
   live).
4. **Withdraw** (`POST /companies/{id}/engagement-requests/{rid}/withdraw`,
   migrasjon 0090): selskapet kan trekke en forespørsel som byrået ennå
   ikke har svart på. Det er samme engangsovergang som byråets
   avgjørelse — `pending` → `withdrawn`, med hvem og når — og raden blir
   stående. En trukket forespørsel kan verken godtas eller trekkes på
   nytt, og selskapet kan spørre igjen etterpå. Selskapet ser sine egne
   forespørsler på `GET /companies/{id}/engagement-requests`
   (`OPPDRAG_LES`, ventende først, de 50 siste); før dette var en sendt
   forespørsel usynlig for den som sendte den.
5. **End** (`POST /companies/{id}/engagements/{eid}/end`): company admin
   sets `valid_to` = today. **`valid_to` is exclusive in access
   resolution**: ending an oppdrag revokes the firm's access
   immediately, and the history row stays forever.

### Byrået inviterer sine egne klienter (#419 F1, migrasjon 0121)

Flyten over starter hos selskapet. En regnskapsfører som flytter tretti
klienter til regnmed, skulle da be tretti kunder registrere seg og sende
en forespørsel. Nå kan byrået starte, men ikke fullføre:

1. **Invitasjon** (`POST /firms/{fid}/client-invitations`
   `{orgnr, epost, melding?}`, byråadmin): orgnr slås opp i
   Enhetsregisteret med samme sperrer som onboarding (slettet, konkurs,
   avvikling), og navnet derfra er det kunden ser. Én åpen invitasjon per
   byrå og orgnr; nektes når byrået alt har et aktivt oppdrag. E-posten
   går på samme skinne og logg som alle andre (`utsendelse`).
   **Ingenting opprettes**: intet selskap, intet oppdrag, ingen tilgang.
2. **Svar** (`POST /client-invitations/{iid}/accept` | `/decline`): bare
   personen som logger inn med den inviterte adressen ser invitasjonen
   (`klientinvitasjoner` i `/me`) og kan svare. regnid slipper ingen inn
   før adressen er bekreftet, så invitasjonen når den som eier
   postkassen. En annen adresse, byrået selv og en maskinbruker får 404,
   samme svar som en ukjent id. Godta:
   - Selskapet finnes ikke: det onboardes fra Enhetsregisteret med
     **kunden** som administrator, og byråoppdraget åpnes.
   - Selskapet finnes: kunden må ha `OPPDRAG_ADMIN` der; ellers nektes
     det, og byrået må invitere en av selskapets administratorer.
3. **Oppfølging** (`GET /firms/{fid}/client-invitations`, byråmedlem):
   åpne, godtatte, avslåtte og tilbaketrukne. Byråadmin kan sende på nytt
   og trekke tilbake (`…/resend`, `…/revoke`).

Invitasjonen løses med vilje **ikke** inn automatisk i `/me` slik
medlemsinvitasjoner gjør. En medlemsinvitasjon er en avgjørelse en
administrator alt har tatt. Her er det kunden som avgjør, og det må være
et aktivt valg.

**Hva dette ikke stopper:** hvem som helst kan fortsatt onboarde et
hvilket som helst orgnr selv (`POST /companies`, først til mølla), og et
byrå kunne gjort det også før denne endringen. Vi kan ikke koble en
innlogging til en person i Enhetsregisterets rolleliste før regnid gir
et bekreftet fødselsnummer (ID-porten). Inntil da er invitasjonen
bundet til e-postadressen, og oppdraget kan avsluttes samme dag.

### Omfanget av et oppdrag (#419, migrasjon 0124)

Før dette ga et `regnskap`-oppdrag alltid `bokforing`, og en kunde som
bare ville ha lønnen kjørt, kunne ikke si det. Nå bærer oppdraget en
**rolle**, samme vokabular som medlemmer og integrasjoner får
(docs/auth.md), og tilgangsoppslaget leser den i stedet for å utlede
den av typen.

| Omfang | Rolle | Hva byrået får |
| --- | --- | --- |
| Full regnskapsføring (standard) | `bokforing` | Den daglige økonomien |
| Bare lønn | `lonn` | Lønnen fra ansattregister til a-melding, og lesing av resten. Ikke bilag, faktura eller betaling |
| Lesetilgang | `les` | Ser regnskapet, endrer ingenting, ikke lønn |
| Selskapets egen rolle | navnet | Det rollen gir, minus det som ikke kan delegeres |
| Revisjon | `revisor` | Alltid — omfanget kan ikke velges |

- **Hvor omfanget velges:** selskapet i forespørselen
  (`POST /companies/{id}/engagement-requests` `{firm_id, role?}`, alle
  valgene over), byrået i en klientinvitasjon (`role?`, bare de
  innebygde — byrået ser ikke kundens egne roller). Kunden ser
  omfanget før hun godtar, og e-posten sier det («kjøre lønnen»).
  Uten `role` blir det typens standard. Byrået ser omfanget i
  forespørselen før det svarer.
- **`admin` og `ansatt` kan aldri være omfanget.** Et byrå utenfor
  selskapet styrer ikke hvem som slipper inn, og selvbetjening for én
  ansatt er ikke et oppdrag. API-et nekter med valgene listet, og
  tabellen har samme sperre (`engagement_role_not_governing`). Revisjon
  er bundet til `revisor` i begge lag.
- **En egen rolle som omfang følger rollen.** Deaktiverer selskapet
  rollen, gir oppdraget ingen tilgang lenger — fail-closed, som for et
  medlem (docs/auth.md §7) — selv om oppdraget fortsatt står aktivt.
  Endre omfanget før rollen deaktiveres.
- **Endre omfanget** (`PUT /companies/{id}/engagements/{eid}/role`
  `{role}`, `OPPDRAG_ADMIN`): selskapet kan utvide eller snevre inn uten
  at byrået må godta på nytt — byrået har sagt ja til forholdet, og det
  er selskapets hovedbok. Oppdraget endres aldri på stedet: det gamle
  avsluttes og et nytt åpnes med samme byrå og type i **én
  transaksjon**, så historikken viser hvilken tilgang byrået hadde når.
  Kontaktpersonene for kunden (meldinger) følger med. Et oppdrag som
  ikke har startet, erstattes fra sin egen startdato.

### I portalen

Administrasjon → Oppdrag og integrasjoner. Feilmeldingene fra flyten er
norske, siden de vises til brukeren.

- **Oppdrag** viser aktive og avsluttede oppdrag og selskapets
  forespørsler: ventende med «Trekk tilbake», og de fem siste svarene
  (takket nei, trukket tilbake). Å avslutte et oppdrag spør først og
  navngir byrået og følgen: byrået mister tilgangen med en gang.
- **Omfang** (#419): katalogen har en velger for hva et oppdrag hos en
  regnskapsfører skal gjelde (regnskapsføring, bare lønn, lesetilgang),
  og oppdragstabellen viser omfanget og lar en admin endre det på et
  aktivt regnskapsoppdrag — etter en bekreftelse som sier hva byrået
  får i stedet, og at det gamle oppdraget blir stående i historikken.
  Byrået ser omfanget i forespørselen, velger det i klientinvitasjonen,
  og kunden ser det før hun godtar.
- **Finn et byrå** er et søk, ikke en tabell: katalogen kan ha hundrevis
  av byråer, så navn eller organisasjonsnummer og type snevrer inn, og
  høyst 20 treff vises med antallet sagt. Hver rad sier om byrået har et
  aktivt oppdrag, er forespurt eller kan spørres.
- Knappene vises bare for den som har `OPPDRAG_ADMIN`; katalogen hentes
  bare for dem. Serveren nekter uansett.
- Hver del lastes for seg, så en feil i én viser «Prøv igjen» uten å
  stoppe de andre, og en handling laster bare den delen den endret.
- Byråvisningen har kortet **Inviter klienter**: orgnr (navnet fra
  Enhetsregisteret vises mens man skriver), kundens e-post og en valgfri
  melding, og listen over invitasjoner med status. Kunden ser
  invitasjonen øverst på «Mine selskaper» med Godta/Avslå. Godta åpner
  det nye selskapet.

### Arbeidskøen per klient (#419 F17)

Med ti eller flere klienter holder ikke en navneliste: regnskapsføreren
må se hvor det haster. `GET /firms/{fid}/clients/work` gir per AKTIV
klient (avsluttede oppdrag er historikk og er ikke med):

- `next_deadline` — neste mva-melding å levere under selskapets
  terminordning (`vat_filing::open_vat_deadlines`, SAMME regel som
  Nøkkeltall på Oversikt: bare terminer selskapet var registrert for,
  ikke de som er levert gjennom regnmed; en sendt termin som venter på
  svar vises bare når ingen annen er åpen), med `sent`.
- `inbox_waiting` — dokumenter i innboksen som verken er bokført eller
  avvist.
- `bank_unmatched` — bankposter uten kobling.
- `bank_consent_until` — når det første av klientens banksamtykker går ut
  (eller gikk ut), `null` uten bankkobling eller uten tillegget. Køen
  viser det fra 14 dager før (docs/bank.md «Varsel om samtykket»).
- `overdue_count`/`overdue_ore` — fakturaer med restbeløp etter forfall
  (samme utledning som fakturalistens `overdue`; kreditnotaer og
  krediterte fakturaer skylder ingenting).

Tallene telles i ÉN spørring over alle klientene (`regnmed-db::work_queue`),
ikke én per klient og tall — siden åpnes av den med flest klienter.

**Tilgangen er per klient, ikke per byrå.** Byråmedlemskap gir adgang
til køen, men hvert tall vises bare der den som spør selv har den
rettigheten klientens egen side ville krevd (`BILAG_LES`, `BANK_LES`,
`FAKTURA_LES`, `RAPPORT_LES`), slått opp gjennom den vanlige
tilgangsvakten. Ellers er tallet `null` — aldri en null som ser ut som
«ingenting å gjøre». Et oppdrag som ikke har startet gir `access: false`
og bare `null`.

I portalen står køen i Klienter-kortet i byråvisningen: under hver
klient lenker hver linje rett dit arbeidet gjøres (mva, innboksen,
banken, forfalte fakturaer), det som haster er merket, og listen
sorteres «Hva som haster» (nærmeste ulevert mva-frist, så flest ting som
venter, så navn) eller «Navn». Tallene hentes for seg, så listen vises
straks.

## Where it is tested

- `regnmed-api/tests/grupper/engagement.rs`
  `the_work_queue_shows_what_waits_in_each_client`: et innboksdokument,
  to bankposter og en forfalt faktura telles i riktig klient, en rolig
  klient viser nuller, et avsluttet oppdrag er borte, et oppdrag som
  ikke har startet gir bare `null` (sett feile med tilgangssjekken
  fjernet), og en utenforstående får 404. Sorteringen og linjene er
  enhetstestet i `ui/portal/src/sections/byra/byra.test.js`.
- `regnmed-core/src/orgnumber.rs` — MOD11 checksum on real orgnrs.
- `regnmed-gov` — registry response parsing (tolerant to extra fields),
  license matching incl. inactive licenses not counting.
- `regnmed-api/tests/grupper/engagement.rs` (real Postgres, also CI): the whole
  loop — directory listing, non-admin refused, request + duplicate
  rejection, firm-member-only visibility and decision, access appearing
  via `/me` after accept and disappearing immediately after end; og
  `the_company_sees_and_withdraws_its_request`: forespørselen er synlig
  for en leser, bare admin kan trekke den, en trukket forespørsel kan
  ikke godtas, og selskapet kan spørre igjen (sett feile med
  `status = 'pending'`-vakten fjernet).
- `regnmed-api/tests/grupper/engagement.rs`
  `the_company_chooses_what_an_engagement_covers`: et «bare lønn»-oppdrag
  gir byrået lønnskjøring og lesing, men nekter bilagsføring (sett feile
  med `e.role` byttet tilbake til typens standard); `admin`, en ukjent
  rolle og et valgt omfang på et revisjonsoppdrag nektes; å utvide til
  `bokforing` avslutter det gamle oppdraget og åpner et nytt, og
  bilagsføring virker straks; samme omfang to ganger nektes.
- `regnmed-api/tests/grupper/client_invitation.rs` (real Postgres, mocked
  Enhetsregisteret, also CI): invitasjonen oppretter ingenting; bare
  adressaten ser og kan godta den (fremmed og byrået selv får 404 — sett
  feile med adressesjekken fjernet); godta gir kunden admin og byrået
  bare et oppdrag; et eksisterende selskap overleveres ikke av en som
  ikke er admin der; avslå etterlater ingenting; duplikat og invitasjon
  under aktivt oppdrag nektes.
- `regnmed-api/tests/grupper/marketplace.rs` (real Postgres, mocked registries
  via env URLs, also CI): preview, checksum rejection, onboarding with
  seeded reskontro-flagged kontoplan and creator-as-admin, double
  onboarding and slettet enhet refused (for firms too, before the
  autorisasjon gate), firm creation refused without autorisasjon and
  recorded with it.
- `regnmed-api/tests/grupper/byramedlemmer.rs` (real Postgres, also CI):
  re-registration of an existing firm refused without side effects,
  invitation → redemption in `/me` → client access in the same
  response, ansatt refused (404) on member administration and
  engagement decisions (with the 400-vs-404 bogus-id probe pinning that
  the status comes from the guard), last-admin demotion/deactivation
  refused, the change trail, and a revoked invitation granting nothing.
  `an_ansatt_can_be_limited_to_chosen_clients`: an ansatt invited to one
  client gets only that one in `/me`, the books, the client list, the work
  queue, billing and the client's own member list (seen to fail with the
  rule removed from the view); a later client stays closed; the contact and
  the chat groups follow; a foreign company, a limited admin and an ansatt
  widening their own access are refused; the trail has before and after.

Browser-verified against the **live** Enhetsregisteret: lookup of
974760673 showed the registry facts in the portal, and onboarding
created the company with 10 seeded accounts.
