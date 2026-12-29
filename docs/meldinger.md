# Meldinger — samtaler mellom folk som jobber sammen

Én kommunikasjonsflate for alle som jobber i samme regnskap: de ansatte i
selskapet, byråets folk, og selskapets agenter. En agent er en bruker
(#101), så den står i kontaktlisten på linje med menneskene: man skriver
til den, og den svarer.

Samtalene er **én-til-én** eller **grupper i ett selskap** (§11), som i
en vanlig meldingsapp: til venstre samtalene med den nyeste meldingen
øverst, til høyre den åpne samtalen, og «Ny melding» for å velge hvem man
vil skrive til.

Migrasjon 0091 · `regnmed-db::chat` · `regnmed-api::chat` ·
`regnmed-mail::chatbus` · portalen: `#/meldinger`, knappen i hver navbar.

## 1. Hvem kan skrive til hvem

**Beregnet hver gang, aldri lagret** (`chat::contacts`), fra de samme
radene som avgjør tilgang til regnskapet:

| Jeg er … | Jeg når … |
| --- | --- |
| aktivt medlem av et selskap | de andre aktive medlemmene, selskapets egne agenter, og kontaktpersonen hos hvert byrå med aktivt oppdrag |
| aktivt medlem av et byrå | mine byråkolleger, og alle aktive medlemmer og agenter i hver klient med aktivt oppdrag |

- **Et selskap når bare sine egne agenter.** En agent er én kontakt per
  selskap den har tilgang til, fordi oppgavene den får skal inn i ett
  bestemt regnskap.
- **Byråets kontaktperson** velges per oppdrag av byråets administrator
  (Byrå → Klienter → «Kontakt for kunden»), lagret i
  `engagement_contact`. Til noen er valgt — og når ingen av de valgte
  lenger er aktive medlemmer som arbeider med klienten — er byråets
  administratorer kontakten, så et oppdrag aldri står uten noen å skrive
  til. Bare aktive medlemmer av byrået som arbeider med klienten kan
  velges (docs/marketplace.md «Klienter per ansatt»).
- **Lesing krever samme rekkevidde som skriving.** Når et oppdrag eller et
  medlemskap avsluttes, forsvinner samtalen fra begge listene med en gang
  (404, som et selskap man har mistet tilgangen til). Radene står —
  meldinger er en del av sporet — men tilgangen gjør det ikke.
- Ingen nye rettigheter: rekkevidden følger medlemskap, oppdrag og
  agentens tilgang. Plattformrollene gir ingen rekkevidde, og det gjør
  heller ikke støttetilgang (docs/auth.md §8).

## 2. Modellen

| Tabell | Hva | Regel |
| --- | --- | --- |
| `chat_conversation` | én samtale; `direct_key` = de to sorterte person-id-ene (+ selskapet for en agent), unik | innsettings-bar |
| `chat_participant` | de to i samtalen, med `read_until` | bare `read_until` kan oppdateres |
| `chat_message` | det som ble sagt; `task_id` når meldingen var en ordre til en agent | innsettings-bar — en rettelse er en ny melding |
| `chat_message_document` | vedlegg = dokument i et selskaps bilagsinnboks | innsettings-bar |
| `engagement_contact` | byråets valgte kontaktpersoner per oppdrag | oppdateres av byråets admin |

To personer har nøyaktig én samtale (to for en agent i to selskaper).
Å åpne en samtale som finnes, gir den som finnes — fra hvilken side som
helst.

## 3. Å skrive til en agent er å gi den en oppgave

En melding til en agent oppretter en `agent_oppgave` (#103) i agentens
selskap, med meldingen, vedleggene og de siste ti meldingene i samtalen
som bestilling. Det finnes altså **ingen ny vei inn i hovedboken**:
oppgavekøen, workeren og agentens egen rolle er de samme som før, og
agenten gjør bare det rollen dens tillater. Attesteringspolicyen
(`krev_for_maskin`) gjelder uendret for alt den bokfører.

- Har agenten et åpent **spørsmål** (`sporsmal`) i samtalen, blir neste
  melding et SVAR på den oppgaven (en `pagar`-hendelse) i stedet for en ny
  oppgave — agenten fortsetter med hele historikken.
- Agentens svar (`sporsmal`, `utfort`, `avvist`) legges tilbake i samme
  samtale (`chat::mirror_task_answer`). Bare integrasjonen oppgaven ble
  gitt til, snakker i samtalen — avgjort på identitet, ikke navn. Et
  menneske som avslutter oppgaven i oppgavevisningen, snakker ikke i
  agentens navn.
- **En melding blir ikke stående ubesvart fordi agenten ikke kan kjøre.**
  En agent regnmed kjører (en modell er satt opp her, eller
  klienthemmeligheten er lagret), men som mangler aktiv modell,
  klienthemmelighet eller tilgang, svarer med et `sporsmal` som sier hva
  som mangler og hvor en administrator ordner det — så er neste melding
  forsøket på nytt. En agent uten noen av delene kjøres ikke av regnmed:
  en kundes egen MCP-agent ser nøyaktig slik ut, og den skal aldri få
  beskjed om at den er ødelagt. Der sier samtalen fra i stedet
  (`runs_here: false`): agenten svarer bare der den kjøres.
- **«Ny samtale» (migration 0098, 2026-11-19).** Siden hver bestilling
  bærer de siste meldingene, og en agent stoler på det den selv svarte
  før, kom et galt svar tilbake i hver ny bestilling — i prod rapporterte
  agenten samme gale saldo tre ganger og bekreftet sitt eget tall. Knappen
  «Ny samtale» i en agentsamtale (`POST …/restart`) skriver en rad i
  `chat_restart` (innsettings-bar): fra da av sendes ingenting fra før
  merket med neste bestilling, og et åpent spørsmål fra før blir ikke
  fortsatt — neste melding er en ny oppgave. INGENTING slettes: meldingene
  står i tråden som før, med en strek der samtalen startet på nytt
  (`ny_start` i svaret). Gjelder bare samtaler med en agent; mellom to
  mennesker er det ingenting å glemme.
- **En agent starter ikke samtaler og skriver ikke til andre agenter**:
  den svarer gjennom oppgavene sine. #103s egenskap («en agent skriver
  ikke sine egne ordrer») består.
- **Agenten leser rommet selv, og sier hvor langt den er kommet** (#254).
  Bestillingen bærer bare de siste linjene; MCP-verktøyet
  `oppgave_samtale` (`GET /companies/{id}/agent/oppgaver/{oid}/samtale`)
  gir agenten resten av samtalen oppgaven ble gitt i, eldste først, i
  sider på 30 (høyst 100) bakover med `eldre_enn`. Bare agenten oppgaven
  ble gitt til, og bare mens den fortsatt er med i rommet — et menneske
  leser rommet i Meldinger med rommets egen vakt, så endepunktet svarer
  404 til alle andre. Ingenting fra før en «Ny samtale» vises, slik det
  heller ikke sendes med en bestilling, og møtelenker er ikke med.
  Fremdrift går gjennom oppgaven, ikke ved siden av: `oppgave_svar` med
  `pagar` og et notat («jeg har bokført 3 av 5») står i samtalen som en
  melding fra agenten, og oppgaven er fortsatt åpen; en `pagar` uten
  notat sier ingenting. **Det finnes bevisst ikke noe verktøy for å
  skrive fritt i Meldinger**: alt en agent sier, står i sporet til en
  oppgave et menneske ga den. Et `@navn` i et notat gir ingen annen agent
  en oppgave — oppgaver lages bare når et menneske skriver.

**Avgjørelse, bevisst:** alle som når agenten kan be den om noe — også en
`ansatt` som selv ikke kan bokføre, og byråets folk. Det er meningen
(«bokfør denne for meg»), og det er slik en menneskelig kollega i
regnskap også jobber: den som ber, står i oppgavens spor
(`opprettet_av`), og den som utfører, gjør det med sin egen myndighet.
Et selskap som ikke vil ha det slik, gir agenten en rolle uten
bokføringsrett eller slår på `krev_for_maskin`.

## 4. Vedlegg er dokumenter i innboksen

Et vedlegg lastes opp til bilagsinnboksen i et selskap **begge jobber i**
(`POST /companies/{id}/inbox`, krever `BILAG_LAST_OPP`), og meldingen
peker på dokumentet. Et bilag hører hjemme der det kan bokføres, hashes
og oppbevares (#96) — ikke i et filarkiv ved siden av. Hvilke selskaper
det gjelder, står i samtalens `attach_to`: agentens selskap, eller
selskapene to mennesker deler. To byråkolleger deler ingen innboks, så
der finnes ikke vedleggsknappen.

Et bilag som **allerede venter** i innboksen (`ny`), kan legges ved:
portalen laster opp med `?reuse_pending=true`, og innboksen svarer med
dokumentet som ligger der (`existing: true`) i stedet for å avvise
duplikatet — samme bilag, ett dokument, nå med en melding om hva som
skal gjøres med det. Et bokført bilag, eller et som er gjort om til et
utlegg, avvises fortsatt: det er behandlet, og en agent som fikk det
igjen kunne bare bokført det to ganger. En avvist kopi sperrer ikke
([bilagsinnboks.md](bilagsinnboks.md)).

Den som ikke har `BILAG_LES` i selskapet, ser filnavnet men kan ikke
åpne filen. Generell fildeling er en egen sak.

## 5. Levering: Postgres er sporet, NATS ringer på døren

```
skriver ──► Postgres ──► NATS REGNMED_CHAT ──► hver API-replika ──► SSE ──► nettleser
                         {samtale, melding,       (én konsument,       «se nå»   GET /chat/…
                          personene i den}         fordeler i minnet)
```

- **Hendelsen bærer bare id-er**, aldri tekst eller navn. Nettleseren
  henter selve meldingene gjennom de vaktede endepunktene, så det finnes
  ett sted som avgjør hvem som får lese.
- **En tapt hendelse koster forsinkelse, aldri en melding.** Portalen
  henter også hvert 30. sekund og når fanen blir synlig igjen.
- Strømmen er JetStream i minnet, fem minutters levetid og maks 1 MiB —
  en buss, ikke et arkiv. Hver API-replika har ÉN ordnet konsument fra
  «nå» og vekker bare sine åpne strømmer for personene hendelsen nevner.
- Agentworkeren kunngjør sine egne svar på samme strøm.
- Uten `NATS_URL` (én prosess i utvikling) går kunngjøringen rett i
  prosessens egen fordeler.
- Nettleseren snakker **aldri** NATS direkte: det ville krevd en
  NATS-identitet per bruker og flyttet tilgangsavgjørelsen ut av
  regnmed. `GET /chat/stream` er server-sent events over den vanlige
  innloggingen; portalen leser den med `fetch` fordi `EventSource` ikke
  kan sende `Authorization`.
- Strømmen sender en første hendelse straks og `X-Accel-Buffering: no`:
  nginx foran prod (og Vite i utvikling) holder ellers svaret tilbake til
  første byte. `text/event-stream` er unntatt gzip (`is_compressible`).

`since` besvares med fem sekunders overlapp: `created_at` er
transaksjonens start, så en melding kan bli synlig etter en med senere
tidsstempel. Klienten fjerner duplikater på id.

## 6. Endepunkter

| Endepunkt | Hva |
| --- | --- |
| `GET /chat/contacts` | hvem jeg kan skrive til, med hvordan (`links`: `colleague`, `agent`, `accountant`, `firm_colleague`, `client`) |
| `GET /chat/conversations` | mine samtaler, nyeste melding først, med uleste |
| `POST /chat/conversations` | åpne `{person_id, company_id?}` — `company_id` for en agent |
| `GET /chat/conversations/{id}?since=&before=&before_id=&limit=` | én side med meldinger (nyeste 30 som standard), motparten, `attach_to` og `older` |
| `POST /chat/conversations/{id}/messages` | `{text, documents}` — til en agent blir det en oppgave |
| `POST /chat/conversations/{id}/read` | `{until}` — merket flyttes bare framover |
| `POST /chat/conversations/{id}/restart` | «Ny samtale» med en agent: ingenting før dette sendes med neste bestilling; svaret bærer `ny_start` (400 mellom mennesker) |
| `GET /companies/{id}/agent/oppgaver/{oid}/samtale` | samtalen en oppgave ble gitt i, for agenten den ble gitt til (§3, #254): `{gruppe, eldre, meldinger: [{message_id, fra, fra_deg, tekst, tidspunkt, oppgave_id}]}`; `?eldre_enn=<message_id>&antall=` blar bakover |
| `GET /chat/unread` | `{unread, conversations}` — antallet alene, grupper medregnet |
| `POST /chat/read-all` | alle samtalene mine er lest (bjellas «Marker alle som lest») |
| `GET /notifications` | bjella: `{varsler: [{type: "melding", conversation_id, fra, agent, tekst, tidspunkt, uleste}]}`, én rad per samtale med uleste; en gruppe har `type: "gruppe"` og gruppens navn i `fra` |
| `GET /chat/stream` | SSE, hendelse `message` uten innhold |
| `GET /firms/{fid}/contacts` | byråets valgte kontakter per oppdrag (byråmedlem) |
| `PUT /firms/{fid}/engagements/{eid}/contacts` | `{person_ids}` — byråets admin; tom liste = administratorene |

## 7. Portalen

- **Knappen i hver navbar** (`ChatButton`, inne i brukermenyen) med antall
  uleste — fra selskapene, byråvisningen, plattformen og selskapslisten.
  Meldinger står også i selskapsmenyen.
- `#/meldinger` er listen, `#/meldinger/ny` velger mottaker,
  `#/meldinger/{id}` er en samtale. Inne i et selskap åpner den samme
  meldingsappen i selskapets ramme (`#/c/{id}/meldinger/…`), så menyen
  blir stående; knappen i navbaren og menypunktet leder dit. Samtalene
  er de samme — de tilhører personen, ikke selskapet. På bred skjerm
  (fra `lg` inne i selskapet, der menyen tar plass; fra `sm` ellers)
  står liste og samtale side om side; **på telefon er det én av dem om gangen**, og adressen
  avgjør hvilken, så telefonens tilbake-knapp virker som ventet.
- Enter sender, Shift+Enter er ny linje; et bilde kan limes rett inn.
  Søkefeltet får fokus når man velger mottaker, og meldingsfeltet når en
  samtale åpnes — men ikke på berøringsskjerm, der fokus betyr et
  tastatur over halve samtalen.

### 7.1 Hele historikken med en agent, og lange tråder i sider (2026-11-18)

**Samtalen med en agent er hele historikken med den**, også oppgavene som
ble gitt fra Oppdrag-kortet (eller over API-et) og aldri var en melding.
I prod hadde tre oppgaver med RegnmedAgent gått den veien, og Meldinger sa
«Ingen samtaler ennå». Nå leses oppgavesporet inn i samtalen
(`chat::agent_history`): bestillingen, og hvert notat i sporet — agentens
spørsmål og svar, menneskets svar — i tidsrekkefølge med chatmeldingene.
Ingenting kopieres; sporet (0064) er fortsatt den ene kilden. Oppgaver som
kom fra en samtale hoppes over, siden de alt ER meldinger der.

- **Bare for den som kan lese køen** (`INTEGRASJON_LES`), samme vakt som
  Oppdrag-kortet.
- **Samtalen finnes der man leter.** Har du historikk med en agent uten
  en samtale ennå, åpnes den når samtalelisten hentes (`open` er en
  upsert på paret), og listen viser historikkens nyeste linje.
- **Hvem som sa det.** Før 0092 lagret en oppgave bare giverens NAVN; har
  den samme navn som deg, vises den som din.

**Ingen tråd sendes hel.** Hver samtale — med en agent, en kollega eller
byrået — åpnes med de nyeste 30 meldingene, og eldre hentes én side om
gangen når man ruller opp (eller trykker «Vis eldre meldinger», for
tastaturet). Markøren er `(created_at, id)`, så to meldinger i samme
mikrosekund verken hoppes over eller kommer to ganger; rulleposisjonen
holdes når en side legges til over. `older` sier om det finnes mer.

### 7.2 Bjella er meldingene, og agenten er en kollega (2026-11-19)

Bjella pekte først på agentspørsmål under Administrasjon → Oppdrag, og
oppgavekortet der hadde sin egen samtaleboks. Det ga to steder å snakke
med samme agent — og et svar skrevet i kortet kom aldri inn i samtalen i
Meldinger. Nå er regelen én: **all kommunikasjon med en agent skjer i
Meldinger, som med en kollega.**

- **Bjella lister uleste meldinger**, én rad per samtale, og lenker rett
  til samtalen. Et spørsmål fra en agent er en melding fra agenten
  (`mirror_task_answer`), så det trenger ingen egen varseltype. `type` på
  hver rad gir rom for andre ting som trenger et blikk senere.
- **Utledet av lesemerkene, aldri lagret for seg.** Å åpne samtalen
  flytter `read_until` og fjerner varselet; «Marker alle som lest» flytter
  alle merkene (`POST /chat/read-all`). Bjella, menymerket på Meldinger og
  samtalelisten leser samme rader og kan ikke være uenige. Markøren på
  Administrasjon og fanen «Oppdrag og integrasjoner» er fjernet.
- **Kortet «Agentenes oppgaver» er sporet, ikke samtalen.** Det har en
  «Skriv til …»-knapp per agent som åpner samtalen, og en tabell over hva
  hver agent er bedt om og hvor det endte. Bestillingen vises slik den
  ble skrevet (`fra_melding`), ikke som ordren med kontekst pakket rundt;
  «Spor» viser hendelsene og ordren slik agenten fikk den. Kortet kan
  trekke en oppgave tilbake, men ikke gi eller besvare en.
- **Oppgaver gitt over API-et** (`POST …/agent/oppgaver`) finnes fortsatt
  og vises i samtalen (§7.1), men besvares over API-et: et svar i
  Meldinger fortsetter bare oppgaver som kom fra samtalen. Giveren varsles
  fortsatt på e-post når agenten spør (docs/agent.md §8.5).

## 8. Ikke bygget ennå

| Hva | Sak |
| --- | --- |
| Et rom for hele selskapet (alle som jobber i det, uten å legges til) | valgt bort i #250; en gruppe med alle dekker det |
| Push-varsel til mobilen (PWA) — e-posten finnes (§14) | #253, andre steg |

## 9. Tester

`tests/grupper/meldinger.rs` (gruppen `tilgang_og_marked`): hvem som når
hvem fra begge sider, en fremmed agent som ikke synes, byråets valgte
kontakt (bare admin velger, bare egne medlemmer), kvittering til agenten
→ oppgave → spørsmål tilbake → svar som fortsetter samme oppgave,
sortering etter nyeste melding, uleste, bjella (agentens spørsmål er
Evas varsel og ingen andres, borte når hun svarer, og tømt av
«Marker alle som lest»), utenforstående = 404, og
samtalen som forsvinner når oppdraget avsluttes. «Ny samtale»: et
åpent spørsmål fra før blir ikke fortsatt, bestillingen bærer ingenting
fra før merket men det som er sagt etter, tråden beholder alle meldingene
og viser merket, og 400 mellom to mennesker — sett feile uten filteret.
`tests/grupper/agent.rs`
`an_agent_reads_the_room_its_order_came_from` (#254): `oppgave_samtale`
over en ekte MCP-klient gir hele rommet, `pagar` med notat havner i
samtalen mens oppgaven står åpen, en `pagar` uten notat gjør det ikke,
agentens `@Annen` gir den andre agenten ingen oppgave, et menneske og en
annen agent får 404, en oppgave gitt utenfor Meldinger har ikke noe rom,
sidene bakover med `eldre_enn` henger sammen uten hull og sier fra når
det ikke er mer, og ingenting fra før «Ny samtale» vises — heller ikke
som et løfte om eldre meldinger. Sett feile med filteret fjernet, og med
`eldre` regnet før filteret.
`an_agents_task_history_is_its_conversation_and_long_threads_page`: en
oppgave gitt fra kortet blir samtalen (bestilling, spørsmål, svar,
resultat i rekkefølge, siste linje i listen), og siden + markøren henter
resten uten hull — sett feile med flettingen slått av. `an_agent_that_cannot_run_says_so_in_the_conversation`: en agent
regnmed ikke kjører, får ingen hendelse og `runs_here: false`; med lagret
hemmelighet men uten modell svarer den med et spørsmål som havner i
samtalen.
`a_group_lives_in_one_company_and_follows_its_reach`: to deltakere er
for få, en fremmed og en byråansatt utenfor skaperens rekkevidde
avvises, en som ikke jobber i selskapet får 404, `@Agent` blir en
oppgave med gruppens navn og samtalen så langt og svaret havner i
gruppen, en agent kan ikke skrive selv, den som legges til har lest det
som er sagt, den som forlater gruppen og byråets folk etter avsluttet
oppdrag får 404 og forsvinner fra medlemslisten, bare skaperen eller
selskapets admin arkiverer, arkivet er lesbart men stengt, og sporet er
nøyaktig fem `added`, én `left` og én `archived`. Sett feile med
selskapsfilteret i vakten fjernet og med rekkeviddesjekken ved
innmelding fjernet.
`regnmed-mail::chatbus` har en rundtur mot en ekte nats-server.
`tests/grupper/anchor_thread.rs`: spørsmålet på et utlegg når den det
gjelder og ingen andre, svaret når den som spurte, merket og bjella
følger lesemerket, «Marker alle som lest» tømmer trådene også, og den som
ikke kan lese ankeret (en annen ansatt, en fremmed, feil selskap) får 404
— sett feile med egne-utlegg-regelen og med utleggets eier fjernet fra
deltakerne.

## 10. Tråder på bilag, faktura og utlegg (#96)

«Hva er dette bilaget?» stilles ved siden av bilaget, ikke på e-post
utenfor sporet. Et innboksdokument, et bilag, en faktura og et utlegg har
hver sin tråd, nederst på siden («Spørsmål og svar»), og listene viser
antall meldinger på raden — uthevet når noe er ulest, så et ubesvart
spørsmål synes i innboksen.

Migrasjon 0139 · `regnmed-db::anchor_thread` ·
`regnmed-api::anchor_thread` · portalen: `Traad.svelte`, `TraadMerke.svelte`.

- **Den som kan lese ankeret, kan lese og skrive i tråden.** Ingen ny
  rettighet og ingen ny vakt: innboksen og bilaget krever `BILAG_LES`,
  fakturaen `FAKTURA_LES`, utlegget utleggets egen regel (den som krever
  og den som førte det inn; alle andre trenger `UTLEGG_LES_ALLE`, og et
  utkast er ingen andres). Å spørre endrer ingenting i regnskapet, så en
  leserett er riktig størrelse — og en tråd står også åpen når
  abonnementet er sperret. Utenfor rekkevidde = 404, som ankeret selv.
- **Innsettings-bar**, som resten av sporet: `anchor_message` kan ikke
  endres eller slettes, en rettelse er en ny melding. Trådene er
  selskapets dokumentasjon og er med i uttaket (`tabeller/`).
- **Lest/ulest per person** (`anchor_read`, bare `read_until` flyttes, og
  bare framover). Å åpne tråden er å lese den; å svare er å ha lest.
- **Bjella** viser tråder du deltar i — har skrevet i, eller utlegget er
  ditt — når noe nytt er sagt, med lenke til ankeret. Spørsmålet på et
  utlegg når altså den det gjelder, og svaret når den som spurte.
  «Marker alle som lest» gjelder trådene også. Bjella sjekker tilgangen
  til ankeret på nytt, så en tråd i et selskap du har mistet tilgangen
  til, forsvinner.
- **Ikke bygget:** e-post om nye meldinger i en tråd (e-posten i §14
  gjelder samtalene og gruppene), sanntid (portalen henter bjella hvert 30. sekund og når
  fanen blir synlig), vedlegg i en tråd (et vedlegg hører hjemme i
  innboksen), byråets kø på tvers av klientene (#252), og sider i lange
  tråder (hele tråden sendes; en tråd på ett bilag er kort).

| Endepunkt | Hva |
| --- | --- |
| `GET /companies/{id}/threads/{kind}` | `{traader: [{anchor_id, meldinger, uleste, siste}]}` for listene; `kind` er `inbox`, `voucher`, `invoice` eller `expense` |
| `GET /companies/{id}/threads/{kind}/{anchor}` | `{meldinger: [{id, fra, egen, tekst, tidspunkt}]}`, eldste først |
| `POST /companies/{id}/threads/{kind}/{anchor}` | `{tekst}` (høyst 8000 tegn) |
| `POST /companies/{id}/threads/{kind}/{anchor}/read` | `{until}` — merket flyttes bare framover |

`GET /notifications` bærer trådene som `{type: "trad", company_id,
selskap, anker, anchor_id, fra, tekst, tidspunkt, uleste}`.

## 11. Grupper (#250, bygget 2026-12-16)

En gruppe er en samtale med tre eller flere deltakere, et navn og
**ett selskap** den hører til, valgt når den opprettes. Migrasjon 0141:
en gruppe er en `chat_conversation` uten `direct_key`, med `name`,
`company_id` og `created_by` (en check sier at en samtale er enten
direkte eller gruppe, aldri begge), og `chat_group_change` er sporet —
`added`, `left` og `archived`, bare innsetting. Den som forlater en
gruppe er en ny rad, aldri en sletting, så sporet viser hvem som var der
når.

**Hvem som kan være med** regnes som all annen rekkevidde, på hvert
kall: de som jobber i selskapet nå — medlemmene, agentene med aktivt
grant, og folkene i et byrå med aktivt oppdrag
(`regnmed-db::chat::works_on`). Den som faller ut av den mengden — et
oppdrag som avsluttes, et medlemskap som deaktiveres — får 404 på
gruppen og ser den ikke i listen, akkurat som et selskap man har mistet
tilgang til. Rad for rad ligger de der fortsatt; de vises bare ikke.

Den som legger noen til, må også **nå dem selv** (§1). En gruppe er
derfor aldri en vei til noen man ikke kunne skrevet direkte til: kunden
kan ikke legge til en byråansatt byrået ikke har valgt som kontakt, men
byråets admin kan legge til sin egen kollega. Den som legges til ser
det som er sagt før, men som lest.

**En agent i gruppen tar imot oppgaver når den nevnes**: en melding som
inneholder `@` og agentens navn er en bestilling, med gruppens navn og
de siste meldingene i gruppen, og svaret legges i gruppen der alle leser
det. Bare én agent per melding (ellers ville én melding hatt to
oppgaver), og den som skriver må selv nå agenten. Uten `@` er en
melding bare en melding. Et åpent spørsmål fra agenten besvares som før
ved å nevne den igjen.

**Arkivering** gjøres av den som opprettet gruppen eller selskapets
admin (`SELSKAP_ADMIN`): ingen kan skrive eller legge til etterpå, men
meldingene kan leses, og hver deltaker kan fortsatt forlate den.

| Endepunkt | Hva |
| --- | --- |
| `GET /chat/groups` | mine grupper i selskaper jeg jobber i, nyeste melding først |
| `POST /chat/groups` | `{company_id, name, person_ids}` — minst to andre |
| `GET /chat/groups/{id}?since=&before=&before_id=&limit=` | én side med meldinger, gruppen og medlemmene som fortsatt jobber i selskapet |
| `POST /chat/groups/{id}/messages` | `{text, documents}` — `@Agent` gir agenten oppgaven |
| `POST /chat/groups/{id}/members` | `{person_ids}` — svarer med dem som faktisk ble lagt til |
| `POST /chat/groups/{id}/leave` | forlat gruppen |
| `POST /chat/groups/{id}/archive` | arkiver (skaperen eller selskapets admin) |
| `POST /chat/groups/{id}/read` | `{until}` — merket flyttes bare framover |

I portalen er adressen `#/meldinger/g-{id}`: én del av stien, og
prefikset sier hvilket endepunkt som svarer. «Ny melding» har «Ny
gruppe» (navn, selskap, deltakere); en åpen gruppe har «Legg til»,
«Forlat» og «Arkiver».

Ikke bygget: å gi nytt navn, å fjerne andre (man forlater selv), og
«Ny samtale» med en agent inne i en gruppe.

## 12. Møter med Glugg (#251, bygget 2026-12-17)

«Start møte» i en samtale eller gruppe åpner et
[Glugg](https://github.com/BogenTech/glugg)-møte for dem som er i den,
så kunden, regnskapsføreren og kollegaene kan gå fra tekst til video
uten å forlate regnmed.

**Nøkkelen er det vanskelige.** I Glugg *er* fragmentet i lenken møtet
(`https://meet.glugg.no/#<128 bit>`): av det avledes rom-id,
signaleringsnøkkel og nøklene per avsender, og Glugg-serveren ser det
aldri. Tre måter å dele lenken på ble vurdert:

1. Lagre lenken i regnmed og vise den til dem i samtalen.
2. Lagre bare en markør og dele lenken bare med dem som er pålogget i
   øyeblikket, uten å lagre den.
3. Full ende-til-ende: et nøkkelpar per nettleser, og lenken kryptert
   til hver deltakers enheter.

**Valgt for v1: (1), med prisen sagt rett ut.** regnmed lagrer lenken,
så regnmed — og den som kan lese tabellen, også en databaseadministrator
— kan bli med i ethvert møte startet herfra. Glugg sin
ende-til-ende-egenskap holder da mot Glugg-serveren, ikke mot regnmed.
(2) beskytter ikke mot operatøren heller (lenken går gjennom serveren),
og den som kommer senere finner ingen lenke. (3) er målet, men krever en
historie for nye og tapte enheter som vi ikke har.

**Det som ikke er et valg: lenken når aldri en agent.** En melding til en
agent tar med de ti siste meldingene i samtalen som bestilling, og den
går til kundens egen modellleverandør. Derfor:

- Møtet er en vanlig melding (migrasjon 0143, bare innsetting, samme
  tråd, samme bjelle) med teksten «Startet et møte.». Lenken ligger i en
  egen kolonne, `chat_message.meeting_url`, og **aldri i `body`** — det er
  bare `body` en agents bestilling leser.
- Lesing av tråden (`chat::message_json`) viser `meeting_url` bare til
  mennesker; en agent med maskintoken ser `null`. `oppgave_samtale`
  (#254) har ikke feltet i det hele tatt.
- En agent kan ikke starte et møte, og en samtale med en agent har ingen
  møteknapp: agenter blir ikke med i møter.

**Lenken lages på serveren**, ikke i nettleseren: 128 tilfeldige bit
(base64url uten utfylling, slik Glugg skriver dem) på verten i
`GLUGG_URL`. Da kan «Bli med i møtet» aldri peke noe annet sted enn til
den Glugg-en som er satt opp. Uten `GLUGG_URL` svarer endepunktene 400,
og `/portal-config` sier `moter: false` så knappen ikke vises. Satt i
test (`https://meet.glugg.no`); prod får den når møtene er prøvd der.

Å starte et møte i Glugg krever en Glugg-konto (e-postkode); de andre
kommer inn som gjester når verten er der. Det er Glugg sin regel, ikke
vår.

| Endepunkt | Hva |
| --- | --- |
| `POST /chat/conversations/{id}/meeting` | start et møte i en samtale (ikke med en agent) |
| `POST /chat/groups/{id}/meeting` | start et møte i en gruppe (ikke arkivert) |

Begge svarer `{message_id, meeting_url}`, og portalen åpner møtet i en ny
fane. Selskapets dataeksport tar med `meeting_url` som resten av
`chat_message`.

Ikke bygget: **slutten på møtet.** Glugg sier ikke fra til regnmed når et
møte er over, så tråden viser bare at det startet; lenken virker så lenge
Glugg slipper inn i rommet. Heller ikke: referat eller sammendrag tilbake
i samtalen (et eget steg, siden agenter ikke er med i møtet).

Testen `a_meeting_link_reaches_people_and_never_an_agent` fester at
lenken ligger på riktig vert med 128-bits nøkkel, at mennesker ser den og
agenten ikke (sett feile uten filteret), at en `@agent`-bestilling etter
møtet ikke inneholder nøkkelen, og at agent, agentsamtale, arkivert
gruppe og manglende `GLUGG_URL` blir avvist.

## 13. Byråets side: køen og byrårommet (#252, bygget 2026-12-17)

Et byrå med seksti klienter har seksti samtaler og ingen plass å se hvor
noen venter. To ting løser det, og ingen av dem gir ny tilgang.

**Køen** (`GET /firms/{fid}/chat/queue`, kortet «Venter på svar» øverst
på Byrå-siden) er samtalene der en kunde venter på byrået: de nyeste
ordene kom utenfra, etter at noen i byrået sist sa noe. Lengst ventetid
først, samlet per klient.

- **Bare samtaler jeg selv er med i.** Køen leser ingen andres meldinger:
  en kollegas direktesamtale med en kunde forblir deres. Det er samme
  regel som overalt ellers (§1) — lesing krever å være i samtalen — og en
  kø som så alle byråets samtaler ville vært en ny vei inn.
- **Hvem som er klienten:** en gruppe hører til ett selskap. En
  direktesamtale har ikke noe selskap, så klienten er selskapet den andre
  er medlem av *gjennom dette byrået* (rekkevidden `client` i §1), som
  også beviser at vedkommende fortsatt er innen rekkevidde. Er
  vedkommende med i to klienter, står samtalen under den første.
- **Et svar fra hvem som helst i byrået er byråets svar** i en gruppe.
- **Bare kunden venter:** den andre i en direktesamtale, selskapets egne
  medlemmer i en gruppe. En agent venter ikke, og det gjør heller ikke et
  annet byrå på samme selskap (en revisor) — ingen av dem teller som
  byråets svar heller.
- **«Nevnt deg»**: en ventende gruppemelding med `@` og navnet mitt,
  med samme helnavn-regel som for agenter (§11).
- Ventetiden regnes fra den første kundemeldingen etter byråets siste
  ord, og antallet er alle kundemeldingene siden da.

**Byrårommet** er en gruppe som hører til **byrået** i stedet for et
selskap (migrasjon 0144: `chat_conversation.firm_id`, og check-en sier
nå at en gruppe har nøyaktig ett av `company_id` og `firm_id`). Hvem som
kan være med regnes som all annen rekkevidde, på hvert kall: byråets
aktive medlemmer (`chat::in_scope`). En kunde kan derfor aldri legges
til, opprette et slikt rom eller lese det (404), og den som slutter i
byrået ser det ikke lenger. Alt annet er som i §11: navn, legg til,
forlat, arkiver (skaperen eller byråets admin), møter (§12).

- Ingen vedlegg: et vedlegg er et dokument i et selskaps bilagsinnboks,
  og byrårommet har ingen (`attach_to` er tom).
- Ingen agenter: agenter jobber i et selskap, ikke i et byrå.
- Byrårommet er ikke i køen: byråets interne prat er ingen som venter.

Ett rom for hele byrået blir ikke laget av seg selv — samme valg som for
selskapene i #250: en gruppe med alle dekker det, og et rom ingen har
opprettet er et rom ingen har bedt om.

| Endepunkt | Hva |
| --- | --- |
| `GET /firms/{fid}/chat/queue` | samtalene der en kunde venter på byrået (bare byråets medlemmer, ellers 404) |
| `POST /chat/groups` | `{firm_id, name, person_ids}` gir byrårommet; `company_id` og `firm_id` samtidig er 400 |

I portalen velger «Ny gruppe» mellom selskapene og «Byrå: …», og
gruppen vises med byråets navn der et selskap ellers står.

Testen `a_byra_sees_who_is_waiting_and_talks_in_its_own_room` fester at
en kunde står i køen til byrået svarer og kommer tilbake ved neste
melding, at en kollegas direktesamtale ikke er min, at en kollegas svar i
en gruppe tømmer køen, at en revisor fra et annet byrå ikke er en kunde
som venter (sett feile med den gamle regelen), «nevnt deg», at en fremmed og en kunde får 404 på
køen (sett feile uten vakten), og at en kunde verken kan være i, lese
eller opprette byrårommet.

## 14. E-post når noen skriver til deg (#253, bygget 2026-12-17)

Bjella og menymerket virker bare når portalen er åpen. E-posten er
dørklokken når den ikke er det.

**Hva som ringer.** Det som er skrevet *til deg* og fortsatt er ulest:

- en melding i en direktesamtale, fra et menneske eller en agent;
- en melding i en gruppe som nevner deg med `@` og hele navnet ditt
  (samme regel som for agenter, §11). Resten av praten i en gruppe ringer
  ikke.

Og bare det som fortsatt når deg, etter samme regel som bjella: en
samtale med noen utenfor rekkevidde, eller en gruppe i et selskap eller
byrå du ikke lenger er i, sender ingenting.

**Når.** En melding må ha ventet i 15 minutter (svarer du i portalen før
det, kommer ingen e-post), være yngre enn en uke (en dørklokke, ikke et
arkiv) og komme etter forrige e-post. Hver person får **høyst én e-post i
timen**, og den samler alt som er kommet: én linje per samtale med hvem
som skrev og en lenke dit.

**Aldri teksten.** E-posten sier hvem og hvor, ikke hva. Det som står i
meldingene, blir bak innloggingen, som hendelsen på NATS som ringer i
portalen. Gruppenavnet og avsenderens navn står i e-posten.

**Én skinne ut.** E-posten går på den samme utgående e-postskinnen som
alt annet (`regnid.mail.send` gjennom `regnmed-mail`), til adressen
IdP-en ga ved innlogging. En integrasjon (agent) får ingen.

**Aldri to ganger.** `regnmed chat-digest` kjøres hvert 10. minutt
(CronJob `regnmed-chat-digest`, `concurrencyPolicy: Forbid`). Hver e-post
får en rad i `chat_email_digest` (migrasjon 0145, bare innsetting) med
tidspunktet for den nyeste meldingen den dekker. Raden skrives i samme
transaksjon som publiserer e-posten, og `(person, covered_until)` er
unik. En kjøring som overlapper eller kjøres på nytt, får derfor ikke
sendt de samme meldingene en gang til, og en publisering som feiler,
ruller raden tilbake så neste kjøring prøver igjen. Radens id er
e-postens `Nats-Msg-Id`, og den er avledet av personen og den nyeste
meldingen (UUID v5), så samme e-post alltid får samme id. Det dekker
det ene hullet transaksjonen har: publiseringen lyktes, men
`commit` feilet. Jobben feiler da, Kubernetes kjører den på nytt etter
sekunder, og strømmen forkaster kopien fordi id-en er sett innenfor
dens to minutters vindu. Kommer forsøket senere enn det, kan
mottakeren få samme varsel to ganger; det er et varsel, ikke et bilag,
og prisen er valgt framfor å miste det.

**Valget er personens eget.** E-posten er på til personen slår den av,
med bryteren nederst i samtalelisten i Meldinger. Valget lagres i
regnmed (`chat_email_setting`, bare innsetting, nyeste rad gjelder),
aldri i IdP-en.

| Endepunkt | Hva |
| --- | --- |
| `GET /chat/settings` | `{email_digest, email}`: om e-posten er på, og adressen den går til |
| `PUT /chat/settings` | `{email_digest}` slår den av eller på; en integrasjon får 400 |

**Ikke bygget:** push-varsel til PWA-en (docs/portal.md, #48), og e-post
om tråder på et bilag, en faktura eller et utlegg (§10).

Testene: `chat_digest::tests` i `regnmed-mail` kjører mot en ekte
nats-server og fester at e-posten nevner den som skrev og ikke teksten,
at en melding som er under 15 minutter gammel venter til neste e-post, at
gruppepraten som ikke nevner deg ikke ringer (sett feile uten
navnesjekken), at ingen adresse gir ingen e-post, at det går minst en
time mellom to e-poster og at samme meldinger aldri sendes to ganger, og
at en lest melding og en avslått e-post ikke gir noe. I API-et fester
`the_email_digest_is_each_persons_own_choice` at valget er på til det
slås av, og at det er personens eget.
