<script>
  // «Godkjenn og send» for the skattemelding (docs/skattemelding.md): the
  // person approves the næringsspesifikasjon above and signs in with
  // ID-porten; a worker has Skatteetaten control it and files it in Altinn
  // with that login, komplett: what is sent is what Skatteetaten assesses.
  // The server decides everything; this shows where the filing stands.
  import { api, post } from "../../lib/api.js";
  import { formatTime, kr } from "../../lib/format.js";
  import { download } from "../../lib/download.js";
  import { harRett } from "../../lib/me.svelte.js";
  import { toast } from "../../lib/toast.svelte.js";
  import { bekreft, skjema } from "../../lib/dialog.svelte.js";
  import { huskTermin, taRetur } from "../../lib/mvaretur.js";

  // personal: an enkeltpersonforetak, filed with the owner's own skattemelding
  // ikkeKomplett, approved by the owner only (#420).
  let { companyId, year, figuresReady, income, wealth, debt, personal = false } = $props();
  // The årsregnskap rules the company follows. No default: it goes to
  // Skatteetaten, so the person chooses.
  let small = $state(null);
  // What the ledger cannot show and the skattemelding must answer: the
  // person states each (regnmed_db::tax_return_filing::STATEMENTS).
  let noLosses = $state(false);
  let notListed = $state(false);
  let noShareholderTransactions = $state(false);
  // An owner states instead (SOLE_PROPRIETOR_STATEMENTS).
  let noAccountingDuty = $state(false);
  let otherBusiness = $state(false);
  let allToOwner = $state(false);
  let ranAllYear = $state(false);
  let replacesSaved = $state(false);
  let allStated = $derived(
    personal
      ? noAccountingDuty && otherBusiness && allToOwner && ranAllYear && replacesSaved
      : small !== null && noLosses && notListed && noShareholderTransactions,
  );

  let loaded = $state(false);
  let available = $state(false);
  let obstacle = $state(null);
  let filing = $state(null);
  let working = $state(false);
  let loadError = $state(null);

  const base = $derived("/companies/" + companyId + "/tax-return-filings");
  const canSend = $derived(harRett(companyId, "SKATTEMELDING_SEND"));

  const FINISH = "Skatteetaten fastsetter skatten ut fra skattemeldingen. Endringer gjør du på skatteetaten.no.";
  // ikkeKomplett: the owner's return is a draft until they send it themselves.
  const FINISH_PERSONAL =
    "Skattemeldingen din er ikke levert ennå. Logg inn på skatteetaten.no, sjekk den og send den inn før fristen.";
  // ikkeKomplett: what Skatteetaten took is a draft, not the return.
  const STATUS_PERSONAL = {
    sendt: ["Utkastet er sendt til Skatteetaten. Venter på svar …", "info"],
    kvittert: ["Skatteetaten har tatt imot utkastet. Skattemeldingen er ikke levert før du sender den.", "warning"],
  };
  const STATUS = {
    opprettet: ["Klar til godkjenning.", "info"],
    godkjent: ["Skatteetaten kontrollerer skattemeldingen …", "info"],
    oppretter_instans: ["Sender til Skatteetaten …", "info"],
    instans_opprettet: ["Sender til Skatteetaten …", "info"],
    sendt: ["Sendt til Skatteetaten. Venter på svar …", "info"],
    kvittert: ["Skatteetaten har tatt imot skattemeldingen.", "success"],
    avvist: ["Skatteetaten avviste skattemeldingen. Rett feilene og send på nytt.", "error"],
    avvik: ["Skatteetatens kontroll fant feil, så ingenting er sendt. Rett feilene og godkjenn på nytt.", "warning"],
    uavklart: ["Vi vet ikke sikkert om skattemeldingen ble sendt. Sjekk Altinn før du gjør noe annet.", "warning"],
    feilet: ["Innsendingen stoppet.", "error"],
    ma_godkjennes: ["Godkjenningen er utløpt. Logg inn på nytt for å sende.", "warning"],
    avbrutt: ["Innsendingen er avbrutt. Ingenting ble sendt inn.", "info"],
  };
  const FILES = {
    grunnlag: "Næringsspesifikasjonen du godkjente",
    konvolutt: "Skattemelding og næringsspesifikasjon",
    validering: "Skatteetatens kontroll",
    kvittering: "Kvittering fra Altinn",
    tilbakemelding: "Svar fra Skatteetaten",
  };
  const ext = (type) => (type === "application/json" ? ".json" : ".xml");
  const WORKING = ["godkjent", "oppretter_instans", "instans_opprettet"];
  const NEW_FROM_START = ["avvik", "avvist", "avbrutt"];
  // The worker keeps collecting the answer; a new sign-in is offered only
  // once it has had time to.
  const ANSWER_WAIT_MS = 30 * 60_000;

  // What the person can do next. The server's flags decide.
  const step = $derived.by(() => {
    if (!filing) return { action: "godkjenn", poll: null };
    if (filing.jobb_aktiv) return { action: null, poll: 2_000 };
    // The worker collects the answer on its own; a new sign-in fetches one
    // that came after the held login ran out.
    if (filing.status === "sendt") {
      const late = Date.now() - Date.parse(filing.sendt_at) > ANSWER_WAIT_MS;
      return { action: late ? "hent" : null, poll: 10_000 };
    }
    if (filing.status === "kvittert" || filing.lukking?.funn === "levert") return { action: null, poll: null };
    if (NEW_FROM_START.includes(filing.status) || filing.lukking) return { action: "godkjenn", poll: null };
    if (!filing.kan_godkjennes) return { action: null, poll: null };
    return { action: filing.status === "opprettet" ? "godkjenn" : "fortsett", poll: null };
  });
  const stopped = $derived(filing && !filing.jobb_aktiv && WORKING.includes(filing.status));
  const shown = $derived(
    !filing
      ? null
      : stopped
        ? [
            filing.kan_vaere_sendt
              ? "Innsendingen stoppet, og vi vet ikke hvor langt den kom. Sjekk Altinn før du gjør noe annet."
              : "Innsendingen stoppet før den var ferdig. Logg inn, så fortsetter vi der den stoppet.",
            "warning",
          ]
        : filing.lukking
          ? [
              filing.lukking.funn === "levert"
                ? "Levert ifølge kontroll i Altinn. regnmed har ikke svaret for denne innsendingen."
                : "Ikke levert ifølge kontroll i Altinn. Du kan starte en ny innsending.",
              "info",
            ]
          : ((filing.personlig && STATUS_PERSONAL[filing.status]) ?? STATUS[filing.status] ?? [filing.status, "info"]),
  );
  const sent = $derived(filing && (filing.status === "sendt" || filing.status === "kvittert"));

  async function load(id, y) {
    const answer = await api(base + "?year=" + y);
    if (id !== companyId || y !== year) return;
    available = answer.tilgjengelig;
    obstacle = answer.hindring;
    filing = answer.filings[0] ?? null;
    loaded = true;
  }

  $effect(() => {
    const [id, y] = [companyId, year];
    loaded = false;
    filing = null;
    loadError = null;
    const retur = taRetur(id, "skattemelding");
    (retur ? finish(retur) : Promise.resolve()).then(() => load(id, y)).catch((e) => (loadError = e.message));
  });

  async function finish(retur) {
    if (retur.error) {
      toast("Innloggingen ble avbrutt. Ingenting er sendt.", false);
      return;
    }
    try {
      await post("/companies/" + retur.companyId + "/tax-return-filings/" + retur.filingId + "/approve", {
        code: retur.code,
        state: retur.state,
      });
      toast("Godkjent. Skatteetaten kontrollerer skattemeldingen.", true);
    } catch (e) {
      toast(e.message, false);
    }
  }

  // Follows the worker while it runs, and the answer while it is awaited.
  $effect(() => {
    const wait = step.poll;
    if (!wait) return;
    void filing;
    const [id, y] = [companyId, year];
    const timer = setTimeout(() => load(id, y).catch(() => {}), wait);
    return () => clearTimeout(timer);
  });

  function toIdporten(url) {
    huskTermin(year);
    location.assign(url);
  }

  async function approve() {
    working = true;
    try {
      const answer = await post(
        base,
        personal
          ? {
              year,
              uten_regnskapsplikt: noAccountingDuty,
              annen_naering: otherBusiness,
              hele_inntekten_til_innehaveren: allToOwner,
              drevet_hele_aaret: ranAllYear,
              erstatter_mellomlagrede_endringer: replacesSaved,
            }
          : {
              year,
              smaa_foretak: small,
              uten_underskudd_og_konsernbidrag: noLosses,
              ikke_boersnotert: notListed,
              uten_ytelser_mellom_aksjonaer_og_selskap: noShareholderTransactions,
            },
      );
      const ok = await bekreft(
        personal
          ? "Du logger inn med ID-porten som innehaver, og innloggingen din godkjenner næringsspesifikasjonen for " +
              year +
              ". regnmed henter skattemeldingen din, lar Skatteetaten kontrollere den og sender den med næringsspesifikasjonen som et utkast. " +
              "Den er ikke levert før du har sjekket og sendt den på skatteetaten.no."
          : "Du logger inn med ID-porten, og innloggingen din godkjenner skattemeldingen for " +
          year +
          ". regnmed henter skattemeldingen Skatteetaten har laget, fyller inn næringsinntekten (" +
          kr(income) +
          " kr), formuen (" +
          kr(wealth) +
          " kr), gjelden (" +
          kr(debt) +
          " kr) og svarene dine om selskapet, lar Skatteetaten kontrollere den og sender den komplett med næringsspesifikasjonen. " +
          "Skatteetaten fastsetter skatten ut fra den.",
        {
          tittel: personal ? "Godkjenne og sende næringsspesifikasjonen?" : "Godkjenne og sende skattemeldingen?",
          ok: "Gå til ID-porten",
        },
      );
      if (ok) toIdporten(answer.authorize_url);
      else await load(companyId, year);
    } catch (e) {
      toast(e.message, false);
      // The filing may be stored even when the sign-in could not start.
      load(companyId, year).catch(() => {});
    } finally {
      working = false;
    }
  }

  async function signInAgain() {
    working = true;
    try {
      const answer = await post(base + "/" + filing.id + "/authorize", {});
      toIdporten(answer.authorize_url);
    } catch (e) {
      toast(e.message, false);
      working = false;
    }
  }

  async function abandon() {
    const ok = await bekreft("Avbryter du, kan du starte en ny innsending for året.", {
      tittel: "Avbryte innsendingen?",
      ok: "Avbryt innsendingen",
      avbryt: "Behold",
      farlig: true,
    });
    if (!ok) return;
    working = true;
    try {
      filing = await post(base + "/" + filing.id + "/abandon", {});
    } catch (e) {
      toast(e.message, false);
    } finally {
      working = false;
    }
  }

  async function closeAfterCheck() {
    const answer = await skjema(
      "Lukk uavklart innsending",
      [
        {
          navn: "funn",
          etikett: "Hva viser Altinn?",
          type: "select",
          valg: [
            ["", "Velg"],
            ["levert", "Skattemeldingen er sendt"],
            ["ikke_levert", "Skattemeldingen er ikke sendt"],
          ],
        },
        { navn: "notat", etikett: "Hva fant du i Altinn?", type: "textarea" },
        { navn: "sjekket", etikett: "Jeg har sjekket skattemeldingen i Altinn", type: "checkbox" },
      ],
      {
        melding:
          "Dette endrer ingenting i Altinn. Navnet ditt, tidspunktet, funnet og notatet lagres. Er den ikke sendt, kan du starte en ny innsending.",
        ok: "Lukk innsendingen",
        farlig: true,
      },
    );
    if (!answer) return;
    if (!answer.funn || !answer.sjekket) {
      toast("Velg hva Altinn viser, og bekreft at du har sjekket.", false);
      return;
    }
    working = true;
    try {
      filing = await post(base + "/" + filing.id + "/close-unresolved", {
        funn: answer.funn,
        notat: answer.notat,
        sjekket_altinn: true,
      });
    } catch (e) {
      toast(e.message, false);
    } finally {
      working = false;
    }
  }
</script>

<section class="mt-6 grid gap-3" aria-labelledby="skattemelding-innsending">
  <h3 id="skattemelding-innsending" class="font-semibold">Send til Skatteetaten</h3>
  {#if loadError}
    <p class="text-error" role="alert">Status for innsendingen kunne ikke hentes: {loadError}</p>
  {:else if !loaded}
    <span class="loading loading-dots loading-sm" aria-label="Henter status"></span>
  {:else}
    {#if filing}
      <div class="alert alert-soft alert-{shown[1]}" role="status" aria-live="polite">
        <div>
          <p class="font-medium">{shown[0]}</p>
          {#if sent}<p class="text-sm">{filing.personlig ? FINISH_PERSONAL : FINISH}</p>{/if}
          {#if filing.melding}<p class="text-sm">{filing.melding}</p>{/if}
          {#if filing.lukking}
            <p class="text-sm">Kontrollert av {filing.lukking.av}, {formatTime(filing.lukking.tidspunkt)}: {filing.lukking.notat}</p>
          {/if}
          {#if filing.bekreftet_i_altinn}
            <p class="text-sm opacity-80">Bekreftet direkte i Altinn, {formatTime(filing.sendt_at)}.</p>
          {:else if filing.godkjent_av}
            <p class="text-sm opacity-80">
              {sent ? "Sendt" : "Godkjent"} av {filing.godkjent_av},
              {formatTime(filing.sendt_at ?? filing.godkjent_at)}.
            </p>
          {/if}
        </div>
      </div>
      {#if filing.avvik?.length}
        <div>
          <h4 class="font-medium">{filing.status === "kvittert" ? "Skatteetaten sier" : "Dette må rettes"}</h4>
          <ul class="list-disc pl-5 text-sm">
            {#each filing.avvik as finding, i (i)}<li>{finding}</li>{/each}
          </ul>
        </div>
      {/if}
      {#if filing.filer?.length}
        <div class="flex flex-wrap gap-2">
          {#each filing.filer as f (f.navn)}
            <button
              class="btn btn-sm"
              title={"SHA-256 " + f.sha256}
              onclick={() =>
                download(base + "/" + filing.id + "/files/" + f.navn, "skattemelding-" + year + "-" + f.navn + ext(f.content_type))}
            >
              {FILES[f.navn] ?? f.navn}
            </button>
          {/each}
        </div>
      {/if}
    {/if}

    {#if !available}
      <p class="text-sm">{obstacle}</p>
    {:else if !canSend}
      {#if step.action === "godkjenn" || step.action === "fortsett"}
        <p class="text-sm opacity-80">
          Du kan se skattemeldingen, men ikke sende den. Det krever rettigheten «Godkjenne og sende inn
          skattemeldingen».
        </p>
      {/if}
    {:else if step.action === "godkjenn"}
      {#if !figuresReady}
        <p class="text-sm opacity-80">Skattemeldingen kan sendes når hindringene over er borte.</p>
      {:else}
        {#if personal}
          <p class="text-sm opacity-70 max-w-xl">
            Bare innehaveren kan godkjenne, innlogget med sin egen eID. regnmed sender næringsspesifikasjonen med
            skattemeldingen din som et utkast: næringsinntekt {kr(income)} kr. Skattemeldingen er ikke levert før du har
            sjekket og sendt den på skatteetaten.no.
          </p>
          <label class="flex gap-2 items-start text-sm max-w-xl">
            <input type="checkbox" class="checkbox checkbox-sm mt-0.5" bind:checked={noAccountingDuty} />
            Foretaket har ikke regnskapsplikt: eiendelene er under 20 millioner kroner, og det har høyst 20 årsverk.
          </label>
          <label class="flex gap-2 items-start text-sm max-w-xl">
            <input type="checkbox" class="checkbox checkbox-sm mt-0.5" bind:checked={otherBusiness} />
            Næringen er ikke jordbruk, skogbruk, fiske, reindrift, familiebarnehage eller skiferproduksjon.
          </label>
          <label class="flex gap-2 items-start text-sm max-w-xl">
            <input type="checkbox" class="checkbox checkbox-sm mt-0.5" bind:checked={allToOwner} />
            Hele inntekten skal føres på meg som innehaver, ikke fordeles med ektefelle.
          </label>
          <label class="flex gap-2 items-start text-sm max-w-xl">
            <input type="checkbox" class="checkbox checkbox-sm mt-0.5" bind:checked={ranAllYear} />
            Foretaket var i drift hele {year}, ikke startet eller avviklet i løpet av året.
          </label>
          <p class="text-sm opacity-70 max-w-xl">Stemmer ikke dette, leverer du skattemeldingen på skatteetaten.no.</p>
          <label class="flex gap-2 items-start text-sm max-w-xl">
            <input type="checkbox" class="checkbox checkbox-sm mt-0.5" bind:checked={replacesSaved} />
            Jeg vet at innsendingen erstatter endringer jeg har lagret, men ikke sendt, i skattemeldingen på
            skatteetaten.no.
          </label>
        {:else}
          <p class="text-sm opacity-70 max-w-xl">
            Du logger inn med ID-porten og må ha rett til å levere skattemeldingen for selskapet. regnmed sender
            skattemeldingen komplett med næringsspesifikasjonen: næringsinntekt {kr(income)} kr (resultat før skatt),
            formue {kr(wealth)} kr og gjeld {kr(debt)} kr per 31.12. Skatteetaten fastsetter skatten ut fra den.
          </p>
          <fieldset class="flex flex-col gap-1 text-sm">
            <legend class="mb-1">Hvilke regler følger årsregnskapet?</legend>
            <label class="flex gap-2 items-center">
              <input type="radio" class="radio radio-sm" name="regeltype" value={true} bind:group={small} />
              Regnskapslovens regler for små foretak
            </label>
            <label class="flex gap-2 items-center">
              <input type="radio" class="radio radio-sm" name="regeltype" value={false} bind:group={small} />
              Regnskapslovens alminnelige regler
            </label>
          </fieldset>
          <label class="flex gap-2 items-start text-sm max-w-xl">
            <input type="checkbox" class="checkbox checkbox-sm mt-0.5" bind:checked={noLosses} />
            Selskapet har ikke underskudd fra tidligere år å trekke fra, og har verken gitt eller mottatt
            konsernbidrag.
          </label>
          <label class="flex gap-2 items-start text-sm max-w-xl">
            <input type="checkbox" class="checkbox checkbox-sm mt-0.5" bind:checked={notListed} />
            Selskapet er ikke børsnotert, og er ikke heleid av et børsnotert selskap.
          </label>
          <label class="flex gap-2 items-start text-sm max-w-xl">
            <input type="checkbox" class="checkbox checkbox-sm mt-0.5" bind:checked={noShareholderTransactions} />
            Det har ikke vært ytelser mellom selskapet og en personlig aksjonær eller noen som står aksjonæren nær:
            ikke lån, sikkerhetsstillelse, kjøp, salg eller utleie, og ikke utbytte.
          </label>
          <p class="text-sm opacity-70 max-w-xl">Stemmer ikke alt dette, leverer du skattemeldingen på skatteetaten.no.</p>
        {/if}
        <div>
          <button
            class="btn btn-primary"
            onclick={approve}
            disabled={working || !allStated}
            aria-busy={working}
            >Godkjenn og send</button
          >
        </div>
      {/if}
    {:else}
      <div class="flex flex-wrap gap-2">
        {#if step.action === "fortsett"}
          <button class="btn btn-primary" onclick={signInAgain} disabled={working} aria-busy={working}>
            Logg inn og fortsett
          </button>
        {:else if step.action === "hent"}
          <button class="btn btn-sm" onclick={signInAgain} disabled={working} aria-busy={working}>
            Logg inn og hent svaret
          </button>
        {/if}
        {#if filing?.kan_lukkes}
          <button class="btn" onclick={closeAfterCheck} disabled={working}>Lukk etter kontroll i Altinn</button>
        {/if}
        {#if filing?.kan_avbrytes && filing.status !== "opprettet"}
          <button class="btn" onclick={abandon} disabled={working}>Avbryt innsendingen</button>
        {/if}
      </div>
    {/if}
  {/if}
</section>
