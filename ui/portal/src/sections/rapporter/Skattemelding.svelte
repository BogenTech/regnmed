<script>
  // Næringsspesifikasjonen til skattemeldingen (#11, docs/skattemelding.md):
  // resultatregnskap and balanse from the ledger, each line on the
  // standard account Skatteetaten expects, and «Godkjenn og send» below.
  import { api } from "../../lib/api.js";
  import { formatDate, kr } from "../../lib/format.js";
  import LoadError from "../../components/LoadError.svelte";
  import SkattemeldingInnsending from "./SkattemeldingInnsending.svelte";

  let { companyId, year } = $props();

  let data = $state(null);
  let error = $state(null);
  let seq = 0;

  function load() {
    const mine = ++seq;
    data = null;
    error = null;
    api("/companies/" + companyId + "/reports/skattemelding?year=" + year)
      .then((r) => mine === seq && (data = r))
      .catch((e) => mine === seq && (error = e.message));
  }
  $effect(load);
</script>

{#if error}
  <LoadError {error} retry={load} />
{:else if !data}
  <span class="loading loading-spinner loading-sm" role="status" aria-label="Henter næringsspesifikasjonen"></span>
{:else}
  <p class="mb-3">
    {#if data.enkeltpersonforetak}
      Næringsspesifikasjonen til innehaverens skattemelding, hentet fra hovedboken.
    {:else}
      Næringsspesifikasjonen til skattemeldingen for aksjeselskap, hentet fra hovedboken.
    {/if}
    Hver linje er en konto i Skatteetatens kodeliste. Fristen er {formatDate(data.frist)}.
  </p>

  {#if data.hindringer.length}
    <div role="alert" class="alert alert-warning mb-3">
      <ul class="list-disc ml-4">
        {#each data.hindringer as h}<li>{h}</li>{/each}
      </ul>
    </div>
  {/if}
  {#if data.advarsler.length}
    <div class="alert mb-3">
      <ul class="list-disc ml-4">
        {#each data.advarsler as a (a)}<li>{a}</li>{/each}
      </ul>
    </div>
  {/if}

  <table class="table table-sm">
    <caption class="sr-only">Næringsspesifikasjon {year}, beløp i kroner.</caption>
    <thead>
      <tr>
        <th scope="col">Konto</th>
        <th scope="col">Fra hovedboken</th>
        <th scope="col" class="text-right">Beløp</th>
      </tr>
    </thead>
    <tbody>
      {#each data.linjer as l, i (l.del + l.kode)}
        {#if i === 0 || data.linjer[i - 1].del !== l.del}
          <tr><th scope="rowgroup" colspan="3" class="pt-4">{l.del}</th></tr>
        {/if}
        <tr>
          <td>{l.kode}</td>
          <td>{l.kontoer.join(", ")}</td>
          <td class="text-right tabular-nums whitespace-nowrap">{kr(l.belop_ore)}</td>
        </tr>
      {/each}
    </tbody>
    <tfoot>
      <tr><th scope="row" colspan="2">Årsresultat</th><td class="text-right tabular-nums">{kr(data.arsresultat_ore)}</td></tr>
      <tr><th scope="row" colspan="2">Sum eiendeler</th><td class="text-right tabular-nums">{kr(data.eiendeler_ore)}</td></tr>
      <tr>
        <th scope="row" colspan="2">Sum egenkapital og gjeld</th>
        <td class="text-right tabular-nums">{kr(data.egenkapital_og_gjeld_ore)}</td>
      </tr>
    </tfoot>
  </table>
  {#if data.enkeltpersonforetak}
    {@const e = data.enkeltpersonforetak}
    <table class="table table-sm mt-4">
      <caption class="text-left font-semibold">Beregnet personinntekt, beløp i kroner</caption>
      <tbody>
        <tr><th scope="row">Næringsinntekt</th><td class="text-right tabular-nums">{kr(data.inntekt_for_skatt_ore)}</td></tr>
        <tr><th scope="row">− Kapitalinntekter</th><td class="text-right tabular-nums">{kr(e.kapitalinntekt_ore)}</td></tr>
        <tr>
          <th scope="row">− Skjermingsfradrag{#if e.skjermingsfradrag_ore == null}{" "}(satsen er ikke lagt inn ennå){:else if e.skjermingsrente_bp != null}{" "}({(e.skjermingsrente_bp / 100).toLocaleString("nb-NO")} % av {kr(e.skjermingsgrunnlag_ore)}){/if}</th>
          <td class="text-right tabular-nums">{e.skjermingsfradrag_ore == null ? "–" : kr(e.skjermingsfradrag_ore)}</td>
        </tr>
        <tr><th scope="row">Personinntekt</th><td class="text-right tabular-nums">{e.personinntekt_ore == null ? "–" : kr(e.personinntekt_ore)}</td></tr>
        <tr><th scope="row">Privatuttak i året</th><td class="text-right tabular-nums">{kr(e.privatuttak_ore)}</td></tr>
        <tr><th scope="row">Privat innskudd i året</th><td class="text-right tabular-nums">{kr(e.privat_innskudd_ore)}</td></tr>
      </tbody>
    </table>
  {/if}
  <SkattemeldingInnsending
    {companyId}
    {year}
    personal={!!data.enkeltpersonforetak}
    figuresReady={data.hindringer.length === 0}
    income={data.inntekt_for_skatt_ore}
    wealth={data.formue_ore}
    debt={data.gjeld_ore}
  />
{/if}
