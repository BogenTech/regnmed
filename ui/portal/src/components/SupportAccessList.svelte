<script>
  // Support access (docs/auth.md §8) as both sides read it: the customer in
  // Brukere og roller, BogenTech in the platform console. Same facts, same
  // words, so neither sees less than the other.
  import { formatTime } from "../lib/format.js";

  // `kanAvslutte`: which open ones this reader may end.
  let { entries, onEnd, kanAvslutte = () => true } = $props();

  const HENDELSE = {
    changes: "Endringer slått på",
    payroll: "Lønn slått på",
    ended: "Avsluttet",
  };
</script>

<ul class="divide-y divide-base-200 text-sm" aria-label="Støttetilganger">
  {#each entries as e (e.id)}
    <li class="py-3">
      <div class="flex flex-wrap items-center gap-2">
        <span class="font-medium">{e.person}</span>
        <span class="badge badge-sm {e.active ? 'badge-warning' : 'badge-ghost'}">
          {e.active ? "åpen nå" : "avsluttet"}
        </span>
        <span class="opacity-70">
          Åpnet {formatTime(e.created_at)}, {e.active ? "slutter" : "varte til senest"}
          {formatTime(e.expires_at)}
        </span>
        {#if e.active && kanAvslutte(e)}
          <button class="btn btn-sm btn-outline btn-error ml-auto" onclick={() => onEnd(e)}>
            Avslutt tilgangen
          </button>
        {/if}
      </div>
      <p class="mt-1">Begrunnelse: {e.reason}</p>
      {#each e.events as h (h.kind)}
        <p class="text-xs opacity-70">
          {HENDELSE[h.kind] || h.kind} {formatTime(h.at)} av {h.by}{h.customer_contact
            ? ". " + h.customer_contact + " ba om det " + formatTime(h.customer_asked_at)
            : ""}.
        </p>
      {/each}
      {#if e.request_count > 0}
        <details class="mt-1">
          <summary class="cursor-pointer text-xs">
            {e.request_count === 1 ? "1 oppslag eller endring" : e.request_count + " oppslag og endringer"}
          </summary>
          <ul class="mt-1 max-h-60 overflow-y-auto text-xs font-mono break-all">
            {#each e.requests as r, i (i)}
              <li>{formatTime(r.at)} {r.method} {r.path}</li>
            {/each}
          </ul>
          {#if e.request_count > e.requests.length}
            <p class="text-xs opacity-70">Viser de siste {e.requests.length}. Resten er med når dere tar ut data.</p>
          {/if}
        </details>
      {:else}
        <p class="text-xs opacity-70">Ikke brukt.</p>
      {/if}
    </li>
  {/each}
</ul>
