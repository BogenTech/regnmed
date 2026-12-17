<script>
  // Byråets kø over klientsamtalene (#252, docs/meldinger.md §13): der en
  // kunde venter på svar fra byrået, lengst ventetid først, samlet per
  // klient. Bare samtaler jeg selv er med i — kollegers direktesamtaler
  // forblir deres.
  import Card from "../../components/Card.svelte";
  import LoadError from "../../components/LoadError.svelte";
  import { api } from "../../lib/api.js";
  import { formatTime } from "../../lib/format.js";

  let { firmId } = $props();

  let queue = $state(null);
  let feil = $state(null);

  async function load() {
    const id = firmId;
    try {
      const svar = await api("/firms/" + id + "/chat/queue");
      if (id !== firmId) return;
      queue = svar.queue;
      feil = null;
    } catch (e) {
      if (id === firmId) feil = e.message;
    }
  }

  $effect(() => {
    void firmId;
    queue = null;
    load();
  });

  // Per klient, i rekkefølgen den lengst ventende står i.
  const perKlient = $derived.by(() => {
    const grupper = new Map();
    for (const item of queue || []) {
      const key = item.company_id || "";
      if (!grupper.has(key)) grupper.set(key, { company: item.company || "Ukjent klient", items: [] });
      grupper.get(key).items.push(item);
    }
    return [...grupper.values()];
  });
</script>

<Card title="Venter på svar">
  {#if feil}
    <LoadError error={feil} retry={load} />
  {:else if !queue}
    <span class="loading loading-spinner loading-md" aria-label="Henter køen"></span>
  {:else if !queue.length}
    <p class="text-sm opacity-80">Ingen kunder venter på svar fra byrået i samtalene dine.</p>
  {:else}
    {#each perKlient as klient (klient.company)}
      <h3 class="font-medium text-sm mt-2 first:mt-0">{klient.company}</h3>
      <ul class="divide-y divide-base-200" aria-label={"Venter hos " + klient.company}>
        {#each klient.items as item (item.conversation_id)}
          <li>
            <a class="flex gap-3 items-start py-2 hover:bg-base-200 rounded-box px-1" href={"#/meldinger/" + item.open}>
              <span class="min-w-0 flex-1">
                <span class="block truncate">
                  {item.name}
                  {#if item.mentioned}<span class="badge badge-xs badge-primary ml-1">nevnt deg</span>{/if}
                  {#if item.unread}<span class="badge badge-xs ml-1">{item.unread} ulest</span>{/if}
                </span>
                <span class="block text-sm opacity-70 truncate">
                  {item.group ? item.last_author + ": " : ""}{item.last_text}
                </span>
              </span>
              <span class="text-xs opacity-70 shrink-0 text-right">
                venter siden<br />{formatTime(item.waiting_since)}
                {#if item.waiting > 1}<br />{item.waiting} meldinger{/if}
              </span>
            </a>
          </li>
        {/each}
      </ul>
    {/each}
  {/if}
</Card>
