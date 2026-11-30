<script>
  // «Godkjenn og send» for the annual accounts (docs/aarsregnskap.md): the
  // person states what only the company knows, attaches the notes, signs in
  // with ID-porten, and a worker signs the form in Altinn with that login.
  // The server decides everything; this shows where the filing stands.
  import { api, post } from "../../lib/api.js";
  import { formatTime, today } from "../../lib/format.js";
  import { download } from "../../lib/download.js";
  import { harRett } from "../../lib/me.svelte.js";
  import { toast } from "../../lib/toast.svelte.js";
  import { bekreft, skjema } from "../../lib/dialog.svelte.js";
  import { huskTermin, taRetur } from "../../lib/mvaretur.js";

  let { companyId, year, employeesFte, figuresReady } = $props();

  let loaded = $state(false);
  let available = $state(false);
  let obstacle = $state(null);
  let filing = $state(null);
  let working = $state(false);
  let loadError = $state(null);

  let adoptedOn = $state("");
  let confirmedBy = $state("");
  let small = $state(true);
  let auditOptedOut = $state(true);
  let authorizedAccountant = $state(false);
  let notes = $state(null);
  let auditReport = $state(null);

  const base = $derived("/companies/" + companyId + "/annual-accounts-filings");
  const canSend = $derived(harRett(companyId, "ARSREGNSKAP_SEND"));

  const STATUS = {
    opprettet: ["Klar til godkjenning.", "info"],
    godkjent: ["Sender inn til Brønnøysundregistrene …", "info"],
    oppretter_instans: ["Sender inn til Brønnøysundregistrene …", "info"],
    instans_opprettet: ["Sender inn til Brønnøysundregistrene …", "info"],
    signert: ["Signert og sendt inn til Regnskapsregisteret.", "success"],
    avvik: ["Altinn fant feil, så årsregnskapet er ikke sendt. Rett feilene og godkjenn på nytt.", "warning"],
    uavklart: ["Vi vet ikke sikkert om signeringen gikk gjennom. Sjekk Altinn før du gjør noe annet.", "warning"],
    feilet: ["Innsendingen stoppet.", "error"],
    ma_godkjennes: ["Godkjenningen er utløpt. Logg inn på nytt for å sende.", "warning"],
    avbrutt: ["Innsendingen er avbrutt. Ingenting ble sendt inn.", "info"],
  };
  const FILES = {
    hovedskjema: "Hovedskjema",
    underskjema: "Underskjema",
    noter: "Noter",
    revisjonsberetning: "Revisjonsberetning",
    signatur: "Signatur",
    skjema_pdf: "Skjemaet som PDF",
    kvittering: "Kvittering",
  };
  const ext = (type) => (type === "application/pdf" ? ".pdf" : type === "application/json" ? ".json" : ".xml");
  const WORKING = ["godkjent", "oppretter_instans", "instans_opprettet"];
  const NEW_FROM_START = ["avvik", "avbrutt"];

  // What the person can do next. The server's flags decide.
  const step = $derived.by(() => {
    if (!filing) return { action: "godkjenn", poll: null };
    if (filing.jobb_aktiv) return { action: null, poll: 2_000 };
    if (filing.status === "signert" || filing.lukking?.funn === "levert") return { action: null, poll: null };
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
                ? "Levert ifølge kontroll i Altinn. regnmed har ikke kvitteringen for denne innsendingen."
                : "Ikke levert ifølge kontroll i Altinn. Du kan starte en ny innsending.",
              "info",
            ]
          : (STATUS[filing.status] ?? [filing.status, "info"]),
  );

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
    const retur = taRetur(id, "arsregnskap");
    (retur ? finish(retur) : Promise.resolve()).then(() => load(id, y)).catch((e) => (loadError = e.message));
  });

  async function finish(retur) {
    if (retur.error) {
      toast("Innloggingen ble avbrutt. Ingenting er sendt.", false);
      return;
    }
    try {
      await post("/companies/" + retur.companyId + "/annual-accounts-filings/" + retur.filingId + "/approve", {
        code: retur.code,
        state: retur.state,
      });
      toast("Godkjent. Sender inn årsregnskapet.", true);
    } catch (e) {
      toast(e.message, false);
    }
  }

  // Follows the worker while it runs.
  $effect(() => {
    const wait = step.poll;
    if (!wait) return;
    void filing;
    const [id, y] = [companyId, year];
    const timer = setTimeout(() => load(id, y).catch(() => {}), wait);
    return () => clearTimeout(timer);
  });

  function base64(file) {
    return new Promise((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(String(reader.result).split(",")[1] ?? "");
      reader.onerror = () => reject(new Error("Filen kunne ikke leses."));
      reader.readAsDataURL(file);
    });
  }

  function toIdporten(url) {
    huskTermin(year);
    location.assign(url);
  }

  async function approve(event) {
    event.preventDefault();
    if (!notes) {
      toast("Legg ved notene som PDF.", false);
      return;
    }
    working = true;
    try {
      const answer = await post(base, {
        year,
        fastsatt_dato: adoptedOn,
        bekreftet_av: confirmedBy,
        smaa_foretak: small,
        revisjon_valgt_bort: auditOptedOut,
        autorisert_regnskapsforer: authorizedAccountant,
        aarsverk: employeesFte,
        noter_pdf: await base64(notes),
        revisjonsberetning_pdf: !auditOptedOut && auditReport ? await base64(auditReport) : null,
      });
      const ok = await bekreft(
        "Du logger inn med ID-porten, og innloggingen din er signaturen på årsregnskapet for " +
          year +
          ". regnmed sender det til Regnskapsregisteret i Altinn som et selskapsregnskap etter regnskapslovens " +
          "alminnelige regler, for et selskap som ikke er morselskap.",
        { tittel: "Signere og sende årsregnskapet?", ok: "Gå til ID-porten" },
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
            ["levert", "Årsregnskapet er levert"],
            ["ikke_levert", "Årsregnskapet er ikke levert"],
          ],
        },
        { navn: "notat", etikett: "Hva fant du i Altinn?", type: "textarea" },
        { navn: "sjekket", etikett: "Jeg har sjekket årsregnskapet i Altinn", type: "checkbox" },
      ],
      {
        melding:
          "Dette endrer ingenting i Altinn. Navnet ditt, tidspunktet, funnet og notatet lagres. Er det ikke levert, kan du starte en ny innsending.",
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

<section class="mt-6 grid gap-3" aria-labelledby="arsregnskap-innsending">
  <h3 id="arsregnskap-innsending" class="font-semibold">Send til Regnskapsregisteret</h3>
  {#if loadError}
    <p class="text-error" role="alert">Status for innsendingen kunne ikke hentes: {loadError}</p>
  {:else if !loaded}
    <span class="loading loading-dots loading-sm" aria-label="Henter status"></span>
  {:else}
    {#if filing}
      <div class="alert alert-soft alert-{shown[1]}" role="status" aria-live="polite">
        <div>
          <p class="font-medium">{shown[0]}</p>
          {#if filing.melding}<p class="text-sm">{filing.melding}</p>{/if}
          {#if filing.lukking}
            <p class="text-sm">Kontrollert av {filing.lukking.av}, {formatTime(filing.lukking.tidspunkt)}: {filing.lukking.notat}</p>
          {/if}
          {#if filing.godkjent_av}
            <p class="text-sm opacity-80">
              {filing.status === "signert" ? "Signert" : "Godkjent"} av {filing.godkjent_av},
              {formatTime(filing.signert_at ?? filing.godkjent_at)}.
            </p>
          {/if}
        </div>
      </div>
      {#if filing.avvik?.length}
        <div>
          <h4 class="font-medium">Dette må rettes</h4>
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
                download(base + "/" + filing.id + "/files/" + f.navn, "arsregnskap-" + year + "-" + f.navn + ext(f.content_type))}
            >
              {FILES[f.navn] ?? f.navn}
            </button>
          {/each}
        </div>
      {/if}
    {/if}

    {#if !available}
      <p class="text-sm">{obstacle} Last ned underskjemaet og send årsregnskapet i Altinn.</p>
    {:else if !canSend}
      {#if step.action}
        <p class="text-sm opacity-80">Du kan se årsregnskapet, men ikke sende det. Det krever rettigheten «Godkjenne og sende inn årsregnskapet».</p>
      {/if}
    {:else if step.action === "godkjenn"}
      {#if !figuresReady}
        <p class="text-sm opacity-80">Årsregnskapet kan sendes når hindringene over er borte.</p>
      {:else}
        <form class="grid gap-3 max-w-xl" onsubmit={approve}>
          <label class="flex flex-col gap-1 text-sm">
            Dato for fastsettelse av årsregnskapet
            <input class="input input-sm w-44" type="date" required bind:value={adoptedOn} max={today()} />
          </label>
          <label class="flex flex-col gap-1 text-sm">
            Hvem bekrefter fastsettelsen (navn)
            <input class="input input-sm" required maxlength="70" bind:value={confirmedBy} autocomplete="name" />
          </label>
          <label class="flex gap-2 text-sm items-center">
            <input type="checkbox" class="checkbox checkbox-sm" bind:checked={small} />
            Reglene for små foretak er fulgt
          </label>
          <label class="flex gap-2 text-sm items-center">
            <input type="checkbox" class="checkbox checkbox-sm" bind:checked={auditOptedOut} />
            Revisjonen er valgt bort
          </label>
          <label class="flex gap-2 text-sm items-center">
            <input type="checkbox" class="checkbox checkbox-sm" bind:checked={authorizedAccountant} />
            Årsregnskapet er utarbeidet av autorisert regnskapsfører
          </label>
          <label class="flex flex-col gap-1 text-sm">
            Noter (PDF)
            <input
              class="file-input file-input-sm"
              type="file"
              accept="application/pdf"
              required
              onchange={(e) => (notes = e.currentTarget.files[0] ?? null)}
            />
            <span class="opacity-70">regnmed lager ikke notene. Skriv dem selv og legg dem ved her.</span>
          </label>
          {#if !auditOptedOut}
            <label class="flex flex-col gap-1 text-sm">
              Revisjonsberetning (PDF)
              <input
                class="file-input file-input-sm"
                type="file"
                accept="application/pdf"
                required
                onchange={(e) => (auditReport = e.currentTarget.files[0] ?? null)}
              />
            </label>
          {/if}
          <p class="text-sm opacity-70">
            Antall årsverk ({employeesFte || "ikke fylt ut"}) tas fra feltet over. Du logger inn med ID-porten og må ha
            rett til å sende inn årsregnskapet for selskapet i Altinn.
          </p>
          <div>
            <button class="btn btn-primary" disabled={working} aria-busy={working}>Godkjenn og send</button>
          </div>
        </form>
      {/if}
    {:else}
      <div class="flex flex-wrap gap-2">
        {#if step.action === "fortsett"}
          <button class="btn btn-primary" onclick={signInAgain} disabled={working} aria-busy={working}>
            Logg inn og fortsett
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
