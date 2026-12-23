<script>
  // The annual accounts for Regnskapsregisteret (#12, docs/aarsregnskap.md):
  // the RR-0002 figures from the ledger, in the form's own order. The XML
  // file is the underskjema as an end-user system would send it, for filing
  // by hand; «Godkjenn og send» below files it from regnmed.
  import { api } from "../../lib/api.js";
  import { download } from "../../lib/download.js";
  import { formatDate, krWhole } from "../../lib/format.js";
  import LoadError from "../../components/LoadError.svelte";
  import ArsregnskapInnsending from "./ArsregnskapInnsending.svelte";
  import ArsregnskapNoter from "./ArsregnskapNoter.svelte";

  let { companyId, year } = $props();

  let data = $state(null);
  let error = $state(null);
  let employeesFte = $state("");
  let notesSaved = $state(false);
  let notesDirty = $state(false);
  let seq = 0;

  function load() {
    const mine = ++seq;
    data = null;
    error = null;
    api("/companies/" + companyId + "/reports/arsregnskap?year=" + year)
      .then((r) => mine === seq && (data = r))
      .catch((e) => mine === seq && (error = e.message));
  }
  $effect(load);

  const amount = (v) => (v === null || v === undefined ? "" : krWhole(v * 100));

  function downloadXml() {
    const q = employeesFte.trim() ? "&aarsverk=" + encodeURIComponent(employeesFte.trim()) : "";
    download(
      "/companies/" + companyId + "/reports/arsregnskap?year=" + year + "&format=xml" + q,
      "arsregnskap-" + year + "-underskjema.xml",
    );
  }
</script>

{#if error}
  <LoadError {error} retry={load} />
{:else if !data}
  <span class="loading loading-spinner loading-sm" role="status" aria-label="Henter årsregnskapet"></span>
{:else}
  <p class="mb-3">
    Tallene til skjemaet RR-0002 hos Brønnøysundregistrene, hentet fra hovedboken i hele kroner. Fristen er
    {formatDate(data.frist)}.
  </p>

  {#if data.hindringer.length}
    <div role="alert" class="alert alert-warning mb-3">
      <ul class="list-disc ml-4">
        {#each data.hindringer as h}<li>{h}</li>{/each}
      </ul>
    </div>
  {/if}

  <table class="table table-sm">
    <caption class="sr-only">Årsregnskap {year}, beløp i hele kroner.</caption>
    <thead>
      <tr>
        <th scope="col">Linje</th>
        <th scope="col" class="text-right">{year}</th>
        {#if data.har_fjorar}<th scope="col" class="text-right">{year - 1}</th>{/if}
      </tr>
    </thead>
    <tbody>
      {#each data.linjer as l, i (l.linje)}
        {#if i === 0 || data.linjer[i - 1].del !== l.del}
          <tr><th scope="rowgroup" colspan="3" class="pt-4">{l.del}</th></tr>
        {/if}
        <tr class={l.sum ? "font-semibold" : ""}>
          <td>{l.ledetekst}</td>
          <td class="text-right tabular-nums whitespace-nowrap">{amount(l.ar_kr)}</td>
          {#if data.har_fjorar}<td class="text-right tabular-nums whitespace-nowrap">{amount(l.fjor_kr)}</td>{/if}
        </tr>
      {/each}
    </tbody>
  </table>
  {#if data.avrunding_kr}
    <p class="text-sm mt-2">
      Avrunding til hele kroner ga {amount(data.avrunding_kr)} kr i forskjell mellom eiendeler og egenkapital og gjeld.
      Forskjellen er lagt til annen egenkapital.
    </p>
  {/if}

  <div class="flex flex-wrap items-end gap-2 mt-4">
    <label class="flex flex-col gap-1 text-sm">
      Gjennomsnittlig antall årsverk
      <input class="input input-sm w-32" inputmode="decimal" bind:value={employeesFte} placeholder="f.eks. 1,5" />
    </label>
    <button class="btn btn-primary btn-sm" disabled={data.hindringer.length > 0} onclick={downloadXml}>
      Last ned underskjema (XML)
    </button>
  </div>
  <ArsregnskapNoter {companyId} {year} bind:saved={notesSaved} bind:dirty={notesDirty} />
  <ArsregnskapInnsending {companyId} {year} {notesSaved} {notesDirty} employeesFte={employeesFte.trim()} figuresReady={data.hindringer.length === 0} />
{/if}
