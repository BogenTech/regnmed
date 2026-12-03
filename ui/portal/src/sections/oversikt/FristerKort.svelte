<script>
  // Frister from Skatteetaten (docs/frister.md): what was last fetched,
  // and «Hent frister». Shown only where the rail is set up or something
  // was fetched before; the server decides who may fetch.
  import { api, post } from "../../lib/api.js";
  import { formatDate, formatTime } from "../../lib/format.js";
  import { harRett } from "../../lib/me.svelte.js";
  import { toast } from "../../lib/toast.svelte.js";
  import Card from "../../components/Card.svelte";

  // onFetched: the overview reloads, so its mva line shows Skatteetaten's verdict.
  let { companyId, onFetched } = $props();
  let data = $state(null);
  let busy = $state(false);
  const canFetch = $derived(harRett(companyId, "MVA_SEND"));
  const source = { skatt: "Skatt", merverdiavgift: "Mva" };

  $effect(() => {
    const id = companyId;
    data = null;
    api("/companies/" + id + "/frister")
      .then((r) => id === companyId && (data = r))
      .catch(() => {});
  });

  async function fetchNow() {
    // The answer belongs to the company it was asked for.
    const id = companyId;
    busy = true;
    try {
      const r = await post("/companies/" + id + "/frister/fetch", {});
      if (id === companyId) {
        data = r;
        onFetched?.();
      }
      toast("Fristene er hentet fra Skatteetaten", true);
    } catch (e) {
      toast(e.message, false);
      const r = await api("/companies/" + id + "/frister").catch(() => null);
      if (r && id === companyId) data = r;
    } finally {
      busy = false;
    }
  }
</script>

{#snippet line(f, overdue)}
  <li class="flex gap-3 py-1.5">
    <span class="w-24 shrink-0 tabular-nums {overdue ? 'text-error font-medium' : ''}">{formatDate(f.frist)}</span>
    <span class="flex-1 min-w-0">
      <span class={overdue ? "text-error" : ""}>{f.tittel}</span>
      {#if overdue}<span class="badge badge-error badge-soft badge-sm ml-1">forfalt</span>{/if}
      {#if f.beskrivelse}<span class="block text-sm opacity-70">{f.beskrivelse}</span>{/if}
    </span>
    <span class="badge badge-ghost badge-sm shrink-0">{source[f.kilde] ?? f.kilde}</span>
  </li>
{/snippet}

{#if data && (data.satt_opp || data.hentet)}
  <Card title="Frister fra Skatteetaten">
    <div class="flex flex-wrap items-center gap-3">
      <span class="text-sm opacity-70">
        {data.hentet ? "Sist hentet " + formatTime(data.hentet) : "Ikke hentet ennå"}
      </span>
      {#if data.satt_opp && canFetch}
        <button class="btn btn-sm" disabled={busy} onclick={fetchNow}>
          {data.hentet ? "Hent på nytt" : "Hent frister"}
        </button>
      {/if}
    </div>
    {#if data.siste_feil}
      <div role="alert" class="alert alert-warning alert-soft text-sm">
        Siste henting {formatTime(data.siste_feil.tidspunkt)} feilet: {data.siste_feil.melding}
      </div>
    {/if}
    {#if data.kilder_feilet.length}
      <div role="alert" class="alert alert-warning alert-soft text-sm">
        Skatteetaten kunne ikke svare for {data.kilder_feilet.map((k) => (source[k] ?? k).toLowerCase()).join(" og ")},
        så de fristene mangler her.
      </div>
    {/if}
    {#if data.hentet}
      {#if data.forfalte.length || data.kommende.length}
        <ul class="divide-y divide-base-200">
          {#each data.forfalte as f, i (i)}{@render line(f, true)}{/each}
          {#each data.kommende as f, i (i)}{@render line(f, false)}{/each}
        </ul>
      {:else}
        <p class="text-sm opacity-70">Skatteetaten har ingen frister for selskapet nå.</p>
      {/if}
    {:else}
      <p class="text-sm opacity-70">
        Hent fristene for mva-melding og skattemelding slik Skatteetaten har dem. Har selskapet
        egen systembruker, oppdateres de hver natt etter første henting.
      </p>
    {/if}
  </Card>
{/if}
