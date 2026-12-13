<script>
  // Egenkapitaloppstilling for et enkeltpersonforetak (#97): why equity
  // moved, and every withdrawal behind it (bokføringsforskriften § 3-1
  // nr. 5). A difference is said out loud, like on the balance sheet.
  import { api } from "../../lib/api.js";
  import { formatDate, kr } from "../../lib/format.js";
  import LoadError from "../../components/LoadError.svelte";

  let { companyId, from, to } = $props();

  let data = $state(null);
  let error = $state(null);
  let seq = 0;

  function load() {
    const mine = ++seq;
    data = null;
    error = null;
    api("/companies/" + companyId + "/reports/egenkapital?from=" + from + "&to=" + to)
      .then((r) => mine === seq && (data = r))
      .catch((e) => mine === seq && (error = e.message));
  }
  $effect(load);

  let rows = $derived(
    data && [
      ["Egenkapital " + formatDate(from), data.inngaende_ore, true],
      ["Resultat", data.resultat_ore],
      ["Privatuttak", -data.uttak_ore],
      ["Private innskudd", data.innskudd_ore],
      ...(data.andre_endringer_ore ? [["Andre endringer", data.andre_endringer_ore]] : []),
      ["Egenkapital " + formatDate(to), data.utgaende_ore, true],
    ],
  );
</script>

{#snippet list(title, posts)}
  <h3 class="font-semibold mt-6 mb-1">{title}</h3>
  {#if posts.length}
    <ul class="divide-y divide-base-200 text-sm">
      {#each posts as p, i (i)}
        <li class="py-1.5 flex flex-wrap items-baseline gap-x-3">
          <span class="tabular-nums">{formatDate(p.date)}</span>
          <a class="link" href={"#/c/" + companyId + "/hovedbok/" + p.voucher_id}>{p.bilag}</a>
          <span class="order-last basis-full sm:order-none sm:basis-0 sm:grow opacity-70">{p.description || ""}</span>
          <span class="ml-auto tabular-nums whitespace-nowrap">{kr(p.amount_ore)}</span>
        </li>
      {/each}
    </ul>
  {:else}
    <p class="text-sm opacity-70">Ingen i perioden.</p>
  {/if}
{/snippet}

{#if error}
  <LoadError {error} retry={load} />
{:else if !data}
  <span class="loading loading-spinner loading-sm" role="status" aria-label="Henter egenkapitalen"></span>
{:else}
  {#if data.differanse_ore}
    <div role="alert" class="alert alert-error mb-3">
      Oppstillingen går ikke opp. Differansen er {kr(data.differanse_ore)} kr. Kjør verifikasjonsrapporten under Revisjon
      for å finne årsaken.
    </div>
  {/if}
  <table class="table table-sm max-w-xl">
    <caption class="sr-only">Egenkapitaloppstilling, beløp i kroner.</caption>
    <tbody>
      {#each rows as [label, ore, total] (label)}
        <tr class={total ? "font-semibold" : ""}>
          <th scope="row" class={total ? "" : "font-normal"}>{label}</th>
          <td class="text-right tabular-nums whitespace-nowrap">{kr(ore)}</td>
        </tr>
      {/each}
    </tbody>
  </table>
  {#if data.andre_endringer_ore}
    <p class="text-sm opacity-70 mt-2">
      Andre endringer er ført på en annen egenkapitalkonto, for eksempel en åpningsbalanse eller en korreksjon.
    </p>
  {/if}
  {@render list("Uttak", data.uttak)}
  {@render list("Innskudd", data.innskudd)}
{/if}
