<script>
  // Inntektsmelding for sykepenger til Nav (docs/inntektsmelding.md, #184):
  // forespørslene Nav har sendt, et forslag til svar og innsending.
  // Vises bare med LONN_SYKEPENGER_LES — en revisor leser lønn, men skal
  // ikke vite hvem som er syk. Å sende krever LONN_SYKEPENGER_SEND.
  import { api, post, send as sendApi } from "../../lib/api.js";
  import { kr, formatDate, oreOrNull } from "../../lib/format.js";
  import { download } from "../../lib/download.js";
  import { bekreft } from "../../lib/dialog.svelte.js";
  import Card from "../../components/Card.svelte";

  let { companyId } = $props();

  const STATUS = {
    AKTIV: ["Venter på svar", "badge-warning"],
    BESVART: ["Besvart", "badge-success"],
    FORKASTET: ["Trukket av Nav", "badge-ghost"],
  };
  const INNSENDT = {
    MOTTATT: ["Mottatt av Nav", "badge-info"],
    GODKJENT: ["Godkjent", "badge-success"],
    FEILET: ["Avvist av Nav", "badge-error"],
    ikke_sendt: ["Ikke sendt", "badge-error"],
    ukjent: ["Uvisst om Nav fikk den", "badge-warning"],
  };
  const AARSAK = {
    Nyansatt: "Nyansatt i perioden",
    VarigLoennsendring: "Varig lønnsendring",
    Ferietrekk: "Ferietrekk",
  };
  const GRUNNLAG = {
    tre_maneder: "sum / 3",
    kortere_periode: "bare hele måneder etter start eller lønnsendring",
    avtalt_manedslonn: "avtalt månedslønn — ingen hel måned ennå",
    ingen: "ingen hel måned og ingen avtalt månedslønn",
  };

  let data = $state(null);
  let feil = $state(null);
  let henter = $state(false);
  let hentet = $state(null);

  let valgt = $state(null); // navReferanseId
  let utkast = $state(null);
  let utkastFeil = $state(null);
  let sender = $state(false);
  let sendFeil = $state(null);

  // Skjemaet: beløp skrives i kroner slik de leses.
  let agp = $state([]);
  let inntekt = $state("");
  let aarsaker = $state([]);
  let refusjon = $state(true);
  let refusjonBelop = $state("");
  let refusjonSlutt = $state("");

  const restSum = $derived(
    (data?.refusjon?.per_ansatt ?? []).reduce((s, p) => s + p.krav_ore - p.betalt_ore, 0),
  );

  async function last() {
    feil = null;
    try {
      data = await api("/companies/" + companyId + "/payroll/sick-pay");
    } catch (e) {
      data = null;
      feil = e.status === 403 ? null : e.message;
    }
  }
  $effect(() => {
    companyId;
    valgt = null;
    last();
  });

  async function hent() {
    henter = true;
    hentet = null;
    try {
      const r = await post("/companies/" + companyId + "/payroll/sick-pay/fetch");
      hentet = {
        ok: !r.feilet.length,
        tekst:
          (r.nye ? "Nye eller endrede forespørsler: " + r.nye + "." : "Ingen nye forespørsler.") +
          (r.feilet.length ? " Feilet: " + r.feilet.join("; ") : ""),
      };
      await last();
    } catch (e) {
      hentet = { ok: false, tekst: e.message };
    } finally {
      henter = false;
    }
  }

  // The refund claim on Nav (#490).
  let grunnlagFeil = $state(null);
  async function settGrunnlag(e) {
    grunnlagFeil = null;
    try {
      await sendApi("PUT", "/companies/" + companyId + "/payroll/sick-pay/refund-basis", {
        grunnlag: e.currentTarget.value,
      });
      await last();
    } catch (err) {
      grunnlagFeil = err.message;
    }
  }
  function ansattFor(ref) {
    return data.forespoersler.find((f) => f.id === ref)?.ansatt?.navn ?? "Ukjent ansatt";
  }
  function maaned(iso) {
    const [y, m] = iso.split("-");
    return m + "/" + y;
  }

  async function aapne(id) {
    if (valgt === id) {
      valgt = null;
      return;
    }
    valgt = id;
    utkast = null;
    utkastFeil = null;
    sendFeil = null;
    try {
      const u = await api("/companies/" + companyId + "/payroll/sick-pay/" + id + "/draft");
      if (valgt !== id) return;
      utkast = u;
      agp = u.agp_forslag.map((p) => ({ ...p }));
      inntekt = "";
      aarsaker = [];
      refusjon = true;
      refusjonBelop = u.refusjon_forslag_ore == null ? "" : kr(u.refusjon_forslag_ore);
      refusjonSlutt = "";
    } catch (e) {
      if (valgt === id) utkastFeil = e.message;
    }
  }

  function aarsak(a) {
    const navn = AARSAK[a.aarsak] ?? a.aarsak;
    return a.gjelderFra ? navn + " fra " + formatDate(a.gjelderFra) : navn;
  }

  function perioder(ps) {
    return ps.map((p) => formatDate(p.fom) + "–" + formatDate(p.tom)).join(", ");
  }

  let agpDager = $derived(
    agp.reduce((sum, p) => {
      const d = (new Date(p.tom) - new Date(p.fom)) / 86400000 + 1;
      return sum + (Number.isFinite(d) && d > 0 ? d : 0);
    }, 0),
  );
  let ventende = $derived(utkast?.innsendinger.some((s) => s.status === "MOTTATT"));

  async function send(e) {
    e.preventDefault();
    sendFeil = null;
    const inntektOre = utkast.inntekt_paakrevd ? oreOrNull(inntekt) : 0;
    if (utkast.inntekt_paakrevd && inntektOre == null) {
      sendFeil = "Skriv inn månedsinntekten.";
      return;
    }
    const refusjonOre = refusjon ? oreOrNull(refusjonBelop) : null;
    if (refusjon && refusjonOre == null) {
      sendFeil = "Skriv inn refusjonsbeløpet, eller ta bort haken for refusjon.";
      return;
    }
    const endring = utkast.innsendinger.some((s) => s.status === "GODKJENT") || utkast.status === "BESVART";
    const ok = await bekreft(
      (endring ? "En endret inntektsmelding" : "Inntektsmeldingen") + " for " +
        (utkast.ansatt?.navn ?? "den ansatte") +
        " sendes til Nav i selskapets navn, med deg som kontaktperson.",
      { tittel: endring ? "Send endring til Nav" : "Send til Nav", ok: "Send" },
    );
    if (!ok) return;
    sender = true;
    const id = valgt;
    try {
      await post("/companies/" + companyId + "/payroll/sick-pay/" + id + "/submit", {
        agp: utkast.agp_paakrevd ? agp : [],
        inntekt_ore: inntektOre,
        endringsaarsaker: aarsaker,
        refusjon: refusjon
          ? {
              beloep_per_maaned_ore: refusjonOre,
              endringer: refusjonSlutt ? [{ beloep_ore: 0, startdato: refusjonSlutt }] : [],
            }
          : null,
      });
      await last();
      valgt = null;
      await aapne(id);
    } catch (err) {
      sendFeil = err.message;
    } finally {
      sender = false;
    }
  }

  async function oppdaterStatus(sid) {
    try {
      await post("/companies/" + companyId + "/payroll/sick-pay/submissions/" + sid + "/status");
      const id = valgt;
      valgt = null;
      await Promise.all([last(), aapne(id)]);
    } catch (e) {
      sendFeil = e.message;
    }
  }
</script>

{#if data || feil}
  <Card title="Sykepenger: inntektsmelding til Nav">
    {#if feil}
      <div role="alert" class="alert alert-error alert-soft text-sm">{feil}</div>
    {:else}
      <p class="text-sm opacity-70 mb-2">
        Når en ansatt er syk lenger enn arbeidsgiverperioden, ber Nav om en inntektsmelding.
        Forespørslene hentes fra Nav hver dag. Du kontrollerer forslaget og sender.
      </p>
      {#if !data.satt_opp}
        <p class="text-sm mb-2">
          Henting fra Nav er ikke slått på her ennå. Inntektsmeldingen sendes foreløpig på nav.no.
        </p>
      {:else}
        <div class="flex flex-wrap items-center gap-2 mb-2">
          <button class="btn btn-sm" onclick={hent} disabled={henter}>
            {#if henter}<span class="loading loading-spinner loading-xs"></span>{/if}
            Hent fra Nav nå
          </button>
          {#each data.hentinger as h (h.underenhet)}
            <span class="text-xs opacity-70">
              {h.underenhet}: {h.ok === false ? "feilet" : "hentet"}
              {formatDate(h.tidspunkt.slice(0, 10))}
            </span>
          {/each}
        </div>
        {#if hentet}
          <div role="status" class={"alert alert-soft text-sm mb-2 " + (hentet.ok ? "alert-success" : "alert-error")}>
            {hentet.tekst}
          </div>
        {/if}
      {/if}
      {#if data.satt_opp && !data.telefon}
        <div role="alert" class="alert alert-warning alert-soft text-sm mb-2">
          Nav krever selskapets telefonnummer i inntektsmeldingen. Legg det inn under
          <a class="link" href={"#/c/" + companyId + "/admin/firma"}>Firmaopplysninger</a>.
        </div>
      {/if}
      {#if data.uten_underenhet.length}
        <p class="text-xs opacity-70 mb-2">
          Nav kan ikke spørre om {data.uten_underenhet.map((a) => a.navn).join(", ")}: ingen
          underenhet (virksomhet) er registrert på arbeidsforholdet.
        </p>
      {/if}

      {#if !data.forespoersler.length}
        <p class="text-sm opacity-70">Ingen forespørsler fra Nav.</p>
      {:else}
        <div class="overflow-x-auto">
          <table class="table table-sm">
            <thead>
              <tr><th>Ansatt</th><th>Sykmeldt</th><th>Inntektsdato</th><th>Status</th><th></th></tr>
            </thead>
            <tbody>
              {#each data.forespoersler as f (f.id)}
                {@const siste = f.innsendinger[0]}
                <tr class:bg-base-200={valgt === f.id}>
                  <td>{f.ansatt?.navn ?? "Ukjent ansatt (underenhet " + f.underenhet + ")"}</td>
                  <td>{perioder(f.sykmeldt)}</td>
                  <td>{formatDate(f.inntektsdato)}</td>
                  <td>
                    <span class={"badge badge-sm badge-soft " + STATUS[f.status][1]}>{STATUS[f.status][0]}</span>
                    {#if siste}
                      <span class={"badge badge-sm badge-soft " + (INNSENDT[siste.status]?.[1] ?? "")}>
                        {INNSENDT[siste.status]?.[0] ?? siste.status}
                      </span>
                    {/if}
                  </td>
                  <td class="text-right">
                    {#if f.status !== "FORKASTET"}
                      <button class="btn btn-xs" aria-expanded={valgt === f.id} onclick={() => aapne(f.id)}>
                        {valgt === f.id ? "Lukk" : f.status === "BESVART" ? "Endre" : "Svar"}
                      </button>
                    {/if}
                  </td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {/if}

      {#if valgt}
        <div class="border border-base-300 rounded-box p-3 mt-3">
          {#if utkastFeil}
            <div role="alert" class="alert alert-error alert-soft text-sm">{utkastFeil}</div>
          {:else if !utkast}
            <span class="loading loading-spinner" aria-label="Laster forslaget"></span>
          {:else}
            <h3 class="font-semibold mb-1">{utkast.ansatt?.navn ?? "Ukjent ansatt"}</h3>
            <p class="text-sm opacity-70 mb-3">
              Sykmeldt {perioder(utkast.sykmeldt)}{utkast.egenmeldt.length
                ? ", egenmeldt " + perioder(utkast.egenmeldt)
                : ""}. Inntektsdato {formatDate(utkast.inntektsdato)}.
            </p>
            {#if !utkast.ansatt}
              <div role="alert" class="alert alert-warning alert-soft text-sm mb-2">
                Ingen ansatt i regnmed har dette fødselsnummeret på denne underenheten. Kontroller
                arbeidsforholdet før du svarer.
              </div>
            {/if}
            <form onsubmit={send} class="flex flex-col gap-3">
              {#if utkast.agp_paakrevd}
                <fieldset class="fieldset">
                  <legend class="fieldset-legend">Arbeidsgiverperioden ({agpDager} av 16 dager)</legend>
                  {#each agp as p, i (i)}
                    <div class="flex flex-wrap items-center gap-2">
                      <input type="date" class="input input-sm w-40" bind:value={p.fom} aria-label="Fra" required />
                      –
                      <input type="date" class="input input-sm w-40" bind:value={p.tom} aria-label="Til" required />
                      <button type="button" class="btn btn-xs btn-ghost" onclick={() => agp.splice(i, 1)}>
                        Fjern
                      </button>
                    </div>
                  {/each}
                  <button type="button" class="btn btn-xs w-fit" onclick={() => agp.push({ fom: "", tom: "" })}>
                    Legg til periode
                  </button>
                  <p class="label text-wrap">
                    Forslaget er de første 16 fraværsdagene i forespørselen. Rett det hvis du vet om
                    annet fravær.
                  </p>
                </fieldset>
              {/if}

              {#if utkast.inntekt_paakrevd}
                <fieldset class="fieldset">
                  <legend class="fieldset-legend">Beregnet månedsinntekt (kr)</legend>
                  <div class="grid gap-3 sm:grid-cols-2">
                    <div>
                      <p class="text-xs font-semibold">Rapportert til a-ordningen (Nav)</p>
                      {#if utkast.nav?.feil}
                        <p class="text-xs text-error">{utkast.nav.feil}</p>
                      {:else if utkast.nav}
                        {#each utkast.nav.maneder as m (m.maned)}
                          <p class="text-xs">{m.maned}: {m.belop_ore == null ? "–" : kr(m.belop_ore)}</p>
                        {/each}
                        <button type="button" class="btn btn-xs mt-1" onclick={() => (inntekt = kr(utkast.nav.gjennomsnitt_ore))}>
                          Bruk {kr(utkast.nav.gjennomsnitt_ore)}
                        </button>
                      {:else}
                        <p class="text-xs opacity-60">Ikke hentet.</p>
                      {/if}
                    </div>
                    <div>
                      <p class="text-xs font-semibold">Lønnskjøringene i regnmed</p>
                      {#if utkast.regnmed}
                        {#each utkast.regnmed.maneder as m (m.maned)}
                          <p class="text-xs" class:opacity-50={!m.telles}>
                            {m.maned}: {m.belop_ore == null ? "ingen lønnskjøring" : kr(m.belop_ore)}
                            {#if m.feriepenger}<span class="badge badge-xs badge-outline">feriepenger</span>{/if}
                          </p>
                        {/each}
                        <p class="text-xs opacity-70">{GRUNNLAG[utkast.regnmed.grunnlag] ?? ""}</p>
                        {#if utkast.regnmed.gjennomsnitt_ore != null}
                          <button type="button" class="btn btn-xs mt-1" onclick={() => (inntekt = kr(utkast.regnmed.gjennomsnitt_ore))}>
                            Bruk {kr(utkast.regnmed.gjennomsnitt_ore)}
                          </button>
                        {/if}
                      {:else}
                        <p class="text-xs opacity-60">Ingen ansatt å regne for.</p>
                      {/if}
                    </div>
                  </div>
                  <input class="input input-sm w-40 mt-2" inputmode="decimal" bind:value={inntekt}
                    aria-label="Månedsinntekt i kroner" required />
                  {#if utkast.regnmed?.endringsaarsaker.length}
                    <p class="text-xs mt-2">Avviker beløpet fra snittet, oppgi hvorfor:</p>
                    {#each utkast.regnmed.endringsaarsaker as a, i (i)}
                      <label class="label text-sm">
                        <input type="checkbox" class="checkbox checkbox-sm"
                          checked={aarsaker.includes(a)}
                          onchange={(e) => (aarsaker = e.target.checked ? [...aarsaker, a] : aarsaker.filter((x) => x !== a))} />
                        {aarsak(a)}
                      </label>
                    {/each}
                  {/if}
                </fieldset>
              {/if}

              <fieldset class="fieldset">
                <legend class="fieldset-legend">Refusjon</legend>
                <label class="label text-sm">
                  <input type="checkbox" class="checkbox checkbox-sm" bind:checked={refusjon} />
                  Selskapet betaler lønn under sykefraværet og krever refusjon fra Nav
                </label>
                {#if refusjon}
                  <div class="flex flex-wrap items-end gap-2">
                    <label class="flex flex-col gap-1 text-sm">
                      Per måned (kr)
                      <input class="input input-sm w-40" inputmode="decimal" bind:value={refusjonBelop} required />
                    </label>
                    <label class="flex flex-col gap-1 text-sm">
                      Opphører fra (valgfritt)
                      <input type="date" class="input input-sm w-40" bind:value={refusjonSlutt} />
                    </label>
                  </div>
                {/if}
              </fieldset>

              {#if sendFeil}
                <div role="alert" class="alert alert-error alert-soft text-sm">{sendFeil}</div>
              {/if}
              {#if data.kan_sende}
                <button class="btn btn-sm btn-primary w-fit" disabled={sender || ventende || !data.telefon || !data.satt_opp}>
                  {#if sender}<span class="loading loading-spinner loading-xs"></span>{/if}
                  {utkast.status === "BESVART" ? "Send endring til Nav" : "Send til Nav"}
                </button>
                {#if ventende}
                  <p class="text-xs opacity-70">Nav har ikke svart på den forrige ennå. Oppdater statusen først.</p>
                {/if}
              {:else}
                <p class="text-xs opacity-70">Å sende krever rettigheten «Sende inntektsmelding for sykepenger til Nav».</p>
              {/if}
            </form>

            {#if utkast.innsendinger.length}
              <h4 class="font-semibold text-sm mt-4">Sendt</h4>
              <ul class="text-sm">
                {#each utkast.innsendinger as s (s.id)}
                  <li class="flex flex-wrap items-center gap-2">
                    {formatDate(s.sendt.slice(0, 10))} · {s.type} · {s.sendt_av}
                    <span class={"badge badge-sm badge-soft " + (INNSENDT[s.status]?.[1] ?? "")}>
                      {INNSENDT[s.status]?.[0] ?? s.status}
                    </span>
                    {#if s.feilkode || s.feil}<span class="text-xs text-error">{s.feilkode ?? ""} {s.feil ?? ""}</span>{/if}
                    {#if s.status === "MOTTATT" && data.satt_opp}
                      <button class="btn btn-xs" onclick={() => oppdaterStatus(s.id)}>Oppdater status</button>
                    {/if}
                  </li>
                {/each}
              </ul>
            {/if}
          {/if}
        </div>
      {/if}
    {/if}
  </Card>

  {#if data?.refusjon}
    <Card title="Refusjon fra Nav">
      <p class="text-sm opacity-70 mb-2">
        Når selskapet betaler lønn under sykdom og krever refusjon, har selskapet et krav på Nav.
        Kravet beregnes for hver hele måned: virkedager etter arbeidsgiverperioden, refusjonsbeløpet
        per måned × 12 / 260, høyst 6G. Det er et anslag. Navs utbetaling viser det endelige beløpet,
        og en differanse blir stående synlig på konto 1576. Navs oppgjørsrapporter hentes sammen med
        forespørslene og bokføres som innbetaling på 1920. Bilaget viser beløpene uten navn; rapporten
        med navn og fødselsnummer lastes ned her.
      </p>
      <label class="form-control max-w-md mb-2">
        <span class="label-text text-sm">Bokfør kravet</span>
        <select
          class="select select-sm w-full"
          value={data.refusjon.grunnlag}
          onchange={settGrunnlag}
          disabled={!data.kan_sende}
        >
          <option value="claim">når Nav har godkjent inntektsmeldingen (1576 mot 5800)</option>
          <option value="payment">først når Nav betaler</option>
        </select>
      </label>
      {#if !data.kan_sende}
        <p class="text-xs opacity-70 mb-2">Å endre dette krever rettigheten «Sende inntektsmelding for sykepenger til Nav».</p>
      {/if}
      {#if grunnlagFeil}
        <div role="alert" class="alert alert-error alert-soft text-sm mb-2">{grunnlagFeil}</div>
      {/if}
      {#if data.refusjon.krav.length}
        <div class="overflow-x-auto">
          <table class="table table-sm">
            <thead><tr><th>Måned</th><th>Ansatt</th><th class="text-right">Krav</th></tr></thead>
            <tbody>
              {#each data.refusjon.krav as k (k.forespoersel + k.maaned)}
                <tr>
                  <td>{maaned(k.maaned)}</td>
                  <td>{ansattFor(k.forespoersel)}</td>
                  <td class="text-right tabular-nums">{kr(k.krav_ore)}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {:else}
        <p class="text-sm opacity-70">Ingen refusjonskrav er bokført.</p>
      {/if}
      <h3 class="font-semibold text-sm mt-4 mb-1">Utbetalt av Nav</h3>
      {#if !data.refusjon.oppgjor_satt_opp}
        <p class="text-sm opacity-70">Henting av Navs oppgjørsrapporter er ikke satt opp ennå.</p>
      {:else if data.refusjon.oppgjor.length}
        <div class="overflow-x-auto">
          <table class="table table-sm">
            <thead><tr><th>Utbetalt</th><th>Rapport</th><th class="text-right">Beløp</th><th class="text-right">Mot kravet (1576)</th><th class="text-right">Fradrag i avgiftsgrunnlaget</th><th>Bokført</th></tr></thead>
            <tbody>
              {#each data.refusjon.oppgjor as o (o.rapport)}
                <tr>
                  <td>{formatDate(o.utbetalt)}</td>
                  <td class="tabular-nums">
                    <button
                      class="link"
                      onclick={() => download("/companies/" + companyId + "/payroll/sick-pay/settlements/" + o.rapport, "oppgjorsrapport-" + o.rapport + ".csv")}
                      >{o.rapport}</button
                    >
                  </td>
                  <td class="text-right tabular-nums">{kr(o.belop_ore)}</td>
                  <td class="text-right tabular-nums">{kr(o.mot_krav_ore)}</td>
                  <td class="text-right tabular-nums">{kr(o.avgiftsfradrag_ore)}</td>
                  <td>
                    {#if o.ikke_bokfort === "refused"}
                      <span class="text-error">Ikke bokført: {o.avvist_fordi}. Bokfør den for hånd.</span>
                    {:else if o.ikke_bokfort === "before_start"}
                      <span class="opacity-70">Nei, utbetalt før selskapet tok i bruk regnmed</span>
                    {:else}
                      Ja
                    {/if}
                  </td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {:else}
        <p class="text-sm opacity-70">Ingen oppgjørsrapporter fra Nav ennå.</p>
      {/if}
      {#if data.refusjon.per_ansatt.length}
        <h3 class="font-semibold text-sm mt-4 mb-1">Krav og utbetaling per ansatt</h3>
        <p class="text-sm opacity-70 mb-1">
          Sykepenger krevd og utbetalt til nå. En rest under null betyr at Nav har betalt mer enn kravet.
        </p>
        <div class="overflow-x-auto">
          <table class="table table-sm [&_td]:px-1 [&_th]:px-1 sm:[&_td]:px-3 sm:[&_th]:px-3">
            <thead><tr><th>Ansatt</th><th class="text-right">Krav</th><th class="text-right">Betalt</th><th class="text-right">Rest</th></tr></thead>
            <tbody>
              {#each data.refusjon.per_ansatt as p, i (i)}
                <tr>
                  <td>{p.ikke_fordelt ? "Ikke fordelt per ansatt" : (p.ansatt ?? "Ikke registrert som ansatt")}</td>
                  <td class="text-right tabular-nums whitespace-nowrap">{kr(p.krav_ore)}</td>
                  <td class="text-right tabular-nums whitespace-nowrap">{kr(p.betalt_ore)}</td>
                  <td class="text-right tabular-nums whitespace-nowrap">{kr(p.krav_ore - p.betalt_ore)}</td>
                </tr>
              {/each}
            </tbody>
            <tfoot>
              <tr>
                <td colspan="3">Sum rest</td>
                <td class="text-right tabular-nums whitespace-nowrap">{kr(restSum)}</td>
              </tr>
            </tfoot>
          </table>
        </div>
        {#if data.refusjon.saldo_ore !== restSum}
          <p class="text-sm mt-1">
            Saldoen på 1576 er <span class="whitespace-nowrap">{kr(data.refusjon.saldo_ore)}</span>. Forskjellen på
            <span class="whitespace-nowrap">{kr(data.refusjon.saldo_ore - restSum)}</span> er ført på kontoen med andre bilag.
          </p>
        {/if}
      {/if}
    </Card>
  {/if}
{/if}
