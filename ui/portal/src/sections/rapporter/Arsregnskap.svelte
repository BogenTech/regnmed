<script>
  // Årsregnskapet til Regnskapsregisteret (#12, docs/aarsregnskap.md):
  // tallene til skjemaet RR-0002, laget fra hovedboken, i den rekkefølgen
  // skjemaet har dem. Innsending fra regnmed er ikke bygget — tallene
  // føres inn i Altinn, der styret signerer med ID-porten. XML-filen er
  // underskjemaet slik et sluttbrukersystem sender det.
  import { api } from "../../lib/api.js";
  import { download } from "../../lib/download.js";
  import { formatDate, krWhole } from "../../lib/format.js";
  import LoadError from "../../components/LoadError.svelte";

  let { companyId, year } = $props();

  let data = $state(null);
  let error = $state(null);
  let aarsverk = $state("");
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

  const belop = (v) => (v === null || v === undefined ? "" : krWhole(v * 100));

  function lastNed() {
    const q = aarsverk.trim() ? "&aarsverk=" + encodeURIComponent(aarsverk.trim()) : "";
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
        {#each data.hindringer as h (h)}<li>{h}</li>{/each}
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
          <td class="text-right tabular-nums whitespace-nowrap">{belop(l.ar_kr)}</td>
          {#if data.har_fjorar}<td class="text-right tabular-nums whitespace-nowrap">{belop(l.fjor_kr)}</td>{/if}
        </tr>
      {/each}
    </tbody>
  </table>
  {#if data.avrunding_kr}
    <p class="text-sm mt-2">
      Avrunding til hele kroner ga {belop(data.avrunding_kr)} kr i forskjell mellom eiendeler og egenkapital og gjeld.
      Forskjellen er lagt til annen egenkapital.
    </p>
  {/if}

  <div class="flex flex-wrap items-end gap-2 mt-4">
    <label class="flex flex-col gap-1 text-sm">
      Gjennomsnittlig antall årsverk
      <input class="input input-sm w-32" inputmode="decimal" bind:value={aarsverk} placeholder="f.eks. 1,5" />
    </label>
    <button class="btn btn-primary btn-sm" disabled={data.hindringer.length > 0} onclick={lastNed}>
      Last ned underskjema (XML)
    </button>
  </div>
  <p class="text-sm mt-3">{data.innsending}</p>
{/if}
