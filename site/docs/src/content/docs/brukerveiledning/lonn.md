---
title: Lønn og a-melding
description: Ansatte, skattekort, lønnskjøring, lønnsslipp og a-melding. Hva som er bygget, hva som bare er prøvd i test, og hva regnmed nekter å gjøre.
sidebar:
  order: 30
---

Lønn finner du i menyen under **Lønn**. Les denne siden først: lønn i regnmed er ikke en komplett lønnsmodul, og dokumentasjonen sier det rett ut i stedet for å love mer.

## Hva som virker

- fastlønn og timelønn (timelønn fra låste timer)
- trekk fra skattekortet: prosent, trekktabell og frikort
- arbeidsgiveravgift per sone
- feriepenger, med avsetning og avgift på avsetningen
- lønnsslipp som PDF
- pensjonsinnretning og arbeidsgiveravgift av pensjonspremie i a-meldingen
- retting av en feil lønnskjøring, også i a-meldingen
- a-melding som lages og valideres mot Skatteetatens skjema, og som kan sendes

## Hva som ikke virker ennå

- **Sone Ia.** Se under «Arbeidsgiveravgift».
- **Endringsbestilling av skattekort.** I dag henter du kortet på nytt med en knapp.

## Ansatte

Under **Ansatte** registrerer du hver ansatt med «Registrer ansatt». Listen viser fødselsdato, aldri fødselsnummer. Nummeret lagres fordi a-meldingen krever det, men leses bare der det trengs. I kolonnen **Kontonummer** legger du inn kontoen lønnen skal betales til. Endringer logges.

For at a-meldingen skal kunne lages må arbeidsforholdet være komplett: virksomhet (underenhet), yrkeskode, stillingsprosent, timer per uke for en full stilling, arbeidstidsordning, ansettelsesform og siste lønnsendring. Listen viser «mangler N» per ansatt, og et skjema lar deg fylle ut feltene. Regnmed fyller aldri inn noe for deg. Det som mangler, mangler synlig.

Når en ansatt slutter, setter du sluttdato og årsak i ansattlisten. Uten sluttdato rapporteres vedkommende som ansatt hver måned, og a-meldingen krever årsaken sammen med datoen. Ved pensjon og dødsfall velger du «Den ansatte sa opp selv».

**Koble til portalbruker.** En ansatt leser egen lønnsslipp når personen er koblet til en bruker. Det skjer ved at du inviterer den ansatte fra ansattlisten med e-postadressen vedkommende logger inn med. Koblingen settes når invitasjonen løses inn. Du velger aldri fra en liste, og regnmed gjetter aldri på navn.

## Skattekort

Under **Skattekort** henter regnmed kortene fra Skatteetaten, så du slipper å taste prosenten. Det krever at selskapet har godtatt kundevilkårene (Administrasjon → Firmaopplysninger). Svaret er ofte klart etter noen sekunder. Er det ikke det, bruker du «Hent svaret».

Bare kort for **inneværende år** hentes. Kort for neste år hentes i januar, før årets første kjøring. Glemmer du det, sier lønnskjøringen fra om hver ansatt som fortsatt har fjorårets trekk.

Regnmed setter bare det lønnskjøringen kan regne riktig:

| Kortet sier | Regnmed |
| --- | --- |
| Prosent over 10,5 måneder | settes |
| Prosent over 12 måneder (blant annet kildeskatt) | settes, merket 12 måneder |
| Trekktabell | settes |
| Frikort uten beløpsgrense | settes til ingen trekk |
| Frikort med beløpsgrense | settes med grensen |
| Annet antall måneder | beholdes, med en merknad |
| Ikke skattekort | beholdes, med en merknad |

Det som beholdes får en merknad med grunnen, og lønnskjøringen sier fra om hver ansatt der kortet ikke ble satt. Ingen kjøring går stille forbi et kort som ikke kom med.

:::note
En frikortgrense på 0 kr settes ikke. Kortet står med begrunnelsen, og trekket må føres for hånd. Skatteetatens eget testsvar gjør at 0 ikke kan tolkes sikkert.
:::

## Kjøre lønn

Under **Kjør lønn** velger du måned og ser en beregning før noe bokføres («Dette bokføres for …»). Når du bekrefter, blir lønnskjøringen **ett ordinært bilag** i hovedboken, i én transaksjon:

- lønn, forskuddstrekk og netto til utbetaling
- feriepenger: utbetalt denne måneden, og månedens avsetning
- arbeidsgiveravgift, og avgift på avsatte feriepenger

Netto bokføres som skyldig lønn, ikke som bank. Trykk **Betal lønnen** når kjøringen er bokført, så kommer du til Bank → Betalinger, der nettolønnen til hver ansatt står klar. Se [Betale lønn](/brukerveiledning/bank/#betale-lønn). Lønnskjøring og utbetaling er to atskilte, sporbare handlinger.

Samme måned kan ikke kjøres to ganger. Er noe feil, retter du kjøringen.

Hvis selskapet ble opprettet før 11. november 2026 og mangler noen av lønnskontoene, nekter regnmed kjøringen før noe bokføres og sier hvilke kontoer som mangler. Legg dem til under Hovedbok → Kontoplan.

### Rett en feil lønnskjøring

En bokført kjøring kan ikke endres. Du tilbakefører den og kjører måneden på nytt:

1. Trykk **Rett** på kjøringen under **Lønnskjøringer og a-melding**, og skriv hva som var feil. Hele kjøringen tilbakeføres med et nytt bilag.
2. Rett det som var årsaken, for eksempel skattekortet eller månedslønnen til den ansatte.
3. Kjør lønnen på nytt under **Kjør lønn**. Måneden og utbetalingsdatoen er fylt ut, og de som var med sist, er krysset av. Overstyrte du brutto eller feriepenger sist, må du skrive det inn igjen. Godkjent kjøregodtgjørelse og diett kommer med igjen.
4. Hadde du sendt a-meldingen, står måneden øverst under **Lønnskjøringer og a-melding**. Trykk **Åpne a-meldingen** og send den. Den nye erstatter den gamle.

Skulle måneden ikke hatt noen lønn, hopper du over punkt 3.

Har du alt betalt ut lønnen, viser forhåndsvisningen forskjellen mellom den gamle og den nye. Den må du betale ut eller kreve tilbake. Gi den ansatte den nye lønnsslippen.

Lønnskjøringer for senere måneder regnes ikke om. Se over dem hvis feilen påvirket trekket i desember eller et frikort med beløpsgrense. Leverte du a-meldingen som fil et annet sted enn i regnmed, må du også rette den der.

## Trekk

- **Prosenttrekk** fra skattekortet.
- **Tabelltrekk** regnes med Skatteetatens egen trekkrutine, sjekket mot hele den publiserte tabellfilen for 2026 og 2027. Et år uten innlagte konstanter stopper kjøringen i stedet for å bruke fjorårets.
- **Feriepenger er trekkfrie** når de utbetales året etter at de er opptjent, og det trekkes halv skatt i desember. Begge deler gjelder bare kort over 10,5 måneder. Kort over 12 måneder trekker fullt hver måned.
- **Det trekkes likevel skatt** av feriepenger som er opptjent i år og utbetales fordi den ansatte slutter, og av avtalte feriepenger over 12,34 % av grunnlaget. Gjelder utbetalingen dødsfall, eller løpende utbetaling etter avtale, huker du av for «Trekkfri» i lønnskjøringen.
- **Tillegget for ansatte over 60 år er ikke trekkfritt**, heller ikke når utbetalingen er merket «Trekkfri». Betaler du ut hele fjorårets feriepenger, regner regnmed det ut. Ved delutbetaling må du fylle inn «Herav tillegg over 60».
- **Halv skatt i desember gjelder månedslønn opp til den ansattes gjennomsnitt tidligere i året.** Bonus over gjennomsnittet trekkes fullt. Timelønn, en ansatt uten tidligere lønn i regnmed og et andre halvt trekk i samme utbetalingsår trekkes også fullt, og kjøringen sier fra. For mye trekk kommer tilbake i skatteoppgjøret.
- Trekket **rundes ned til hele kroner**, siden a-meldingen tar hele kroner.

Lønnsslippen sier hvordan trekket ble regnet, for eksempel «35,00 %» eller «tabell 8000».

## Arbeidsgiveravgift

Satsen hentes fra satsregisteret per sone, med kilde på hver rad. Avgiften regnes én gang per kjøring på samlet grunnlag og rundes ned til hele kroner, slik Skatteetaten gjør.

**Sone Ia avvises.** Den reduserte satsen gjelder bare til et fribeløp er brukt opp, og fribeløpet forbrukes også av støtte regnmed ikke ser. Å regne flat sats ville gitt feil avgift til Skatteetaten, så regnmed sier fra i stedet for å tilnærme.

## Feriepenger

Feriepengesatsen settes per ansatt (lovens minimum 10,2 %, eller 12,5 % fra og med opptjeningsåret den ansatte fyller 59). Tillegget på 2,3 prosentpoeng gjelder bare opp til 6G av årets lønn, mens 10,2 % gjelder all lønn. Hver kjøring avsetter feriepenger og avgift på dem. Utbetalte feriepenger trekker ned gjelden. De er ingen ny kostnad.

**Sluttoppgjør.** Den som slutter, skal ha alle opptjente feriepenger i siste lønn. Sett sluttdatoen først. Da er «Sluttoppgjør: betal ut alt opptjent» huket av i lønnskjøringen, og regnmed regner ut beløpet, også det som opptjenes i samme kjøring. Ble det glemt, står den ansatte i listen i senere måneder til feriepengene er betalt. Feriepenger opptjent før dere tok i bruk regnmed må du skrive inn selv, og de holder ikke den ansatte i listen: betal dem i siste lønn.

Hvis feriepengegjeld stammer fra noe annet enn lønnskjøringene (åpningsbalanse, import, manuelt bilag), kan regnmed ikke knytte den til en ansatt. Kjøringen sier fra med beløpet. Den delen må avsettes manuelt.

## Tjenestepensjon (OTP)

De fleste arbeidsgivere må ha en pensjonsordning for de ansatte. Avtalen inngår du med en pensjonsinnretning, og den regner ut premien. I regnmed gjør du to ting, begge i kortet **Tjenestepensjon (OTP)** under **Lønn**:

1. **Registrer avtale** med organisasjonsnummeret til pensjonsinnretningen, ikke til en agent eller megler. Den blir med i a-meldingen hver måned. Bytter dere, setter du **Siste dag** på den gamle avtalen og registrerer den nye.
2. **Registrer premie** når en premie er betalt. Oppgi datoen den ble betalt og arbeidsgivers andel, med administrasjonskostnader. Trekk fra det de ansatte har betalt selv, og det som er dekket av premiefondet. Regnmed bokfører arbeidsgiveravgiften av premien og tar den med i a-meldingen for måneden.

Selve fakturaen fra pensjonsinnretningen bokfører du som en vanlig leverandørfaktura.

Hadde du alt sendt a-meldingen for måneden, står måneden øverst under **Lønnskjøringer og a-melding**. Trykk **Åpne a-meldingen** og send den som erstatning. Registrerte du feil beløp, velger du **Annuller** og registrerer premien på nytt.

Kjør lønnen for måneden i regnmed før du registrerer den første premien. En premie betalt før dere tok i bruk regnmed, meldes fra lønnssystemet dere brukte da.

Kortet sier fra når stillingsprosentene i ansattlisten tyder på at dere har plikt til pensjonsordning uten å ha registrert en avtale. Ordningen skal være på plass innen seks måneder etter at vilkårene ble oppfylt. Regnmed ser ikke alt loven spør om, så er du i tvil, spør regnskapsføreren.

## Lønnsslipp

Hver ansatt har en lønnsslipp som PDF per kjøring. En ansatt med portalbruker ser bare sin egen. Andre krever lønnsrettigheter (se [Tilgang og roller](/brukerveiledning/tilgang-og-roller/)).

## A-melding

Fra en lønnskjøring lager regnmed en a-melding som er validert mot Skatteetatens offisielle skjema. Meldingen følger **utbetalingsmåneden**, ikke lønnsmåneden. Alle arbeidsforhold rapporteres hver måned til og med sluttmåneden, også en måned uten lønn. En måned uten kjøring får en egen melding med bare arbeidsforholdene.

Regnmed bruker bare koder fra Skatteetatens publiserte lister, og **nekter** når et felt som reglene krever mangler. Et oppdiktet felt blir godtatt av Skatteetaten og er feil hos NAV, og det er verre enn en melding som ikke sendes. Feilmeldingen sier hva som mangler.

### Send a-meldingen

Første gang må selskapet kobles til Altinn: gå til Administrasjon → Firmaopplysninger, trykk **«Koble til Altinn»** og godkjenn i Altinn. Det må gjøres av noen med fullmakt i selskapet, som regel daglig leder. Selskapet må også ha godtatt kundevilkårene.

1. Trykk **Sjekk** på lønnskjøringen. Mangler det noe, står det hva du må rette.
2. Trykk **«Send til Skatteetaten»**. Fristen er den 5. i måneden etter utbetalingen.
3. Se under «Innsendinger» at meldingen er mottatt, og om Skatteetaten har funnet avvik.

:::note
Innsendingen er godkjent i Skatteetatens testmiljø, men ingen har brukt den i produksjon ennå. Se etter svaret fra Skatteetaten før du regner meldingen som levert. Du kan også laste ned meldingen med «Last ned XML» og levere den selv.
:::

## Sykepenger og refusjon fra Nav

Når en ansatt er syk lenger enn arbeidsgiverperioden, ber Nav om en inntektsmelding. Under **Lønn** henter regnmed forespørslene fra Nav hver dag. Du kontrollerer forslaget og sender inntektsmeldingen derfra.

Krever du refusjon, har selskapet et krav på Nav. Kortet **Refusjon fra Nav** viser kravet per måned og ansatt. Der velger du også når kravet bokføres:

- **Når Nav har godkjent inntektsmeldingen** (standard). For hver hele måned med sykefravær føres et bilag: debet 1576 Krav på refusjon fra Nav, kredit 5800 Refusjon av sykepenger. Endrer du refusjonen senere, eller sykmeldingen blir lengre, føres differansen som et nytt bilag.
- **Først når Nav betaler.** Da føres ingenting før utbetalingen.

Valget er et regnskapsvalg, og det er regnskapsføreren som bør ta det.

Kravet er et anslag: virkedagene etter arbeidsgiverperioden, med refusjonsbeløpet per måned × 12 / 260 per dag, og høyst 6G i året. Nav kjenner ikke sykmeldingsgraden til regnmed, så en gradert sykmelding anslås som full. Navs utbetaling viser det endelige beløpet, og en differanse blir stående synlig på konto 1576. Regnmed skriver den aldri av for deg.

Når Nav betaler, henter regnmed Navs oppgjørsrapport sammen med forespørslene og bokfører innbetalingen: debet 1920 Bankinnskudd, kredit 1576 for sykepengene og kredit 5800 for resten, som feriepenger og foreldrepenger. Bokfører du først ved utbetaling, går alt til 5800. Bilaget viser beløpene per ytelse uten navn, siden hvem som har vært syk ikke skal kunne leses av alle som ser regnskapet. Kortet viser hver utbetaling under **Utbetalt av Nav**, og rapportnummeret laster ned Navs rapport med navn og fødselsnummer. Det krever tilgang til sykepenger, og nedlastingen logges. Innbetalingen avstemmes mot banken som andre innbetalinger. Bruker selskapet en annen bankkonto enn 1920, flytter du beløpet med et vanlig bilag.

Under **Krav og utbetaling per ansatt** ser du hva som er krevd, hva Nav har betalt og hva som gjenstår for hver ansatt. Bruk den når det står en rest på konto 1576 og du vil vite hvem den gjelder. Et beløp under null betyr at Nav har betalt mer enn kravet. Når du har funnet årsaken, fører du differansen med et vanlig bilag. Kortet viser da at saldoen på 1576 er en annen enn summen av restene.

Noen rapporter lagres uten å bokføres, og kortet sier hvorfor:

- **Utbetalt før selskapet tok i bruk regnmed.** Den er bokført i det gamle systemet.
- **Ikke bokført** med en grunn i rødt: rapporten kunne ikke leses, eller tallene gikk ikke opp. Bokfør den for hånd. Rapportene etter den bokføres som vanlig.

Står det at hentingen av oppgjørsrapporter ikke er satt opp, er den ikke slått på ennå for regnmed.

### Lavere arbeidsgiveravgift

Selskapet skal ikke betale arbeidsgiveravgift av lønn og feriepenger som Nav refunderer. Regnmed trekker refusjonen fra avgiftsgrunnlaget i måneden Nav betaler, bokfører den lavere avgiften (debet 2770, kredit 5400) og tar fradraget med i a-meldingen for måneden. Du trenger ikke gjøre noe.

I to tilfeller må du sende en a-melding selv. Måneden står da øverst under **Lønnskjøringer og a-melding**. Trykk **Åpne a-meldingen**, og så:

- **Send som erstatning** når Nav betalte etter at du sendte a-meldingen for måneden.
- **Send til Skatteetaten** når ingen var ansatt i måneden Nav betalte.

Betalte Nav i en måned før den første lønnskjøringen din i regnmed, tar du fradraget med i a-meldingen fra lønnssystemet du brukte da.

Har regnmed ikke kunnet bokføre en rapport, må du også ta med fradraget for den selv.

Se også [Teknisk dokumentasjon: Lønn](/teknisk/lonn/).

<img src="/screens/lonn-light.png" alt="Lønn i regnmed" width="1440" height="900" loading="lazy" />
<img src="/screens/lonn-dark.png" alt="Lønn i regnmed" width="1440" height="900" loading="lazy" />
