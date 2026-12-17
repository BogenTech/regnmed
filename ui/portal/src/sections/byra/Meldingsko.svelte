<script>
  // The byrå's queue over its client conversations (#252,
  // docs/meldinger.md §13): where a client waits on the byrå, longest wait
  // first, grouped per client. Only conversations I am in myself; a
  // colleague's direct conversations stay theirs.
  import Card from "../../components/Card.svelte";
  import LoadError from "../../components/LoadError.svelte";
  import { api } from "../../lib/api.js";
  import { formatTime } from "../../lib/format.js";

  let { firmId } = $props();

  let queue = $state(null);
  let error = $state(null);

  async function load() {
    const id = firmId;
    try {
      const response = await api("/firms/" + id + "/chat/queue");
      if (id !== firmId) return;
      queue = response.queue;
      error = null;
    } catch (e) {
      if (id === firmId) error = e.message;
    }
  }

  $effect(() => {
    void firmId;
    queue = null;
    load();
  });

  // Per client, in the order its longest wait stands in. Keyed by the
  // company's id: two clients can share a name.
  const byClient = $derived.by(() => {
    const clients = new Map();
    for (const item of queue || []) {
      const key = item.company_id || "";
      if (!clients.has(key)) clients.set(key, { key, company: item.company || "Ukjent klient", items: [] });
      clients.get(key).items.push(item);
    }
    return [...clients.values()];
  });
</script>

<Card title="Venter på svar">
  {#if error}
    <LoadError {error} retry={load} />
  {:else if !queue}
    <span class="loading loading-spinner loading-md" aria-label="Henter køen"></span>
  {:else if !queue.length}
    <p class="text-sm opacity-80">Ingen kunder venter på svar fra byrået i samtalene dine.</p>
  {:else}
    {#each byClient as client (client.key)}
      <h3 class="font-medium text-sm mt-2 first:mt-0">{client.company}</h3>
      <ul class="divide-y divide-base-200" aria-label={"Venter hos " + client.company}>
        {#each client.items as item (item.conversation_id)}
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
