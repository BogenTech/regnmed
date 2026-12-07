<script>
  // Før den første fakturaen: et selskap som kommer fra et annet system
  // fortsetter nummerserien derfra (#419 F12). Vises bare så lenge
  // serien ikke er i gang — etter første faktura kan den ikke flyttes.
  import { api, send } from "../../lib/api.js";
  import { toast } from "../../lib/toast.svelte.js";

  let { companyId } = $props();

  let series = $state(null);
  let editing = $state(false);
  let value = $state("");
  let busy = $state(false);

  $effect(() => {
    const id = companyId;
    api("/companies/" + id + "/invoices/series")
      .then((s) => id === companyId && (series = s))
      .catch(() => {});
  });

  async function save(event) {
    event.preventDefault();
    const n = Number(value.trim());
    if (!Number.isInteger(n) || n < 1) return toast("Skriv et helt tall, 1 eller høyere.", false);
    busy = true;
    try {
      series = await send("PUT", "/companies/" + companyId + "/invoices/series", { first_number: n });
      editing = false;
      toast("Neste faktura får nummer " + series.next_number, true);
    } catch (e) {
      toast(e.message, false);
    }
    busy = false;
  }
</script>

{#if series && !series.started}
  <div class="alert mb-4 flex flex-wrap items-center gap-3">
    {#if editing}
      <form class="flex flex-wrap items-end gap-2" onsubmit={save}>
        <div class="fieldset py-0">
          <label class="fieldset-legend" for="series-first">Første fakturanummer i regnmed</label>
          <input
            id="series-first"
            class="input w-40"
            inputmode="numeric"
            bind:value
            aria-describedby="series-help"
          />
        </div>
        <button class="btn btn-primary" type="submit" disabled={busy || !value.trim()}>Lagre</button>
        <button class="btn btn-ghost" type="button" onclick={() => (editing = false)}>Avbryt</button>
        <p id="series-help" class="text-sm opacity-70 w-full">
          Var siste faktura i det gamle systemet nr. 2044, skriver du 2045. Kan endres til den første fakturaen er
          utstedt.
        </p>
      </form>
    {:else}
      <span>Første faktura får nummer <b>{series.next_number}</b>.</span>
      <button
        class="btn btn-sm"
        onclick={() => {
          value = String(series.next_number);
          editing = true;
        }}
      >
        Fortsett nummerserien fra et annet system
      </button>
    {/if}
  </div>
{/if}
