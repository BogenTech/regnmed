<script>
  // The product register from another system as CSV (#73,
  // docs/migration.md). Columns are read from the headers; a row that
  // could not be read is named with its line, so the file can be fixed
  // and sent again: known numbers are updated, never doubled.
  import { untrack } from "svelte";
  import { api } from "../../lib/api.js";
  import { readText } from "../../lib/tekstfil.js";

  let { companyId, startOpen, onChanged } = $props();

  // Bound, not passed straight through: a one-way `open` is set again on
  // every update, which closed the panel over its own result.
  let open = $state(untrack(() => startOpen));

  let busy = $state(false);
  let error = $state(null);
  let result = $state(null);

  async function picked(event) {
    const file = event.target.files[0];
    event.target.value = "";
    if (!file || busy) return;
    busy = true;
    error = result = null;
    try {
      result = await api("/companies/" + companyId + "/import/products", {
        method: "POST",
        headers: { "content-type": "text/csv" },
        body: await readText(file),
      });
      await onChanged();
    } catch (e) {
      error = e.message;
    } finally {
      busy = false;
    }
  }
</script>

<details class="mt-4" bind:open>
  <summary class="cursor-pointer font-semibold">Importer produkter fra et annet system</summary>
  <div class="fieldset mt-2 max-w-xl">
    <label class="fieldset-legend" for="import-produkter">Produktliste (CSV)</label>
    <input
      id="import-produkter"
      type="file"
      class="file-input w-full"
      accept=".csv,.txt"
      disabled={busy}
      aria-describedby="import-produkter-hjelp"
      onchange={picked}
    />
    <p id="import-produkter-hjelp" class="label whitespace-normal">
      Filen må ha nummer, navn og salgspris eks. mva. Mva-kode, inntektskonto og lagerført leses også. Produkter som finnes
      fra før, får navn og pris fra filen. Lagerbeholdningen følger ikke med: før den inn med en varetelling.
    </p>
  </div>
  <div aria-live="polite" class="mt-2">
    {#if busy}
      <div class="flex items-center gap-2"><span class="loading loading-spinner loading-sm"></span> Leser filen …</div>
    {:else if error}
      <div class="alert alert-error" role="alert"><span>{error}</span></div>
    {:else if result}
      <div class="alert alert-soft {result.warnings.length ? 'alert-warning' : 'alert-success'}" role="status">
        <div>
          <strong>{result.opprettet} opprettet, {result.oppdatert} oppdatert.</strong>
          {#if result.warnings.length}
            <ul class="text-sm max-h-60 overflow-y-auto">
              {#each result.warnings as w}<li>{w}</li>{/each}
            </ul>
          {/if}
        </div>
      </div>
    {/if}
  </div>
</details>
