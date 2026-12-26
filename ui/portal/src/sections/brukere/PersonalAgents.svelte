<script>
  // The programs the company's people have connected themselves (Claude,
  // ChatGPT, …) through /mcp. They hold no grant here: each has the access
  // of the person who connected it, so the one thing to decide is whether
  // the company allows them at all (docs/agent.md).
  import { send } from "../../lib/api.js";
  import { formatDate } from "../../lib/format.js";
  import { toast } from "../../lib/toast.svelte.js";
  import Card from "../../components/Card.svelte";

  let { companyId, personal, canChange, onDone } = $props();

  async function setAllowed(input) {
    const allowed = input.checked;
    input.disabled = true;
    try {
      await send("PUT", "/companies/" + companyId + "/integrations/personal-agents", { allowed });
      toast(allowed ? "Personlige agenter er tillatt" : "Personlige agenter er slått av", true);
      onDone();
    } catch (error) {
      input.checked = !allowed;
      toast(error.message, false);
    } finally {
      input.disabled = false;
    }
  }

  async function copy() {
    try {
      await navigator.clipboard.writeText(personal.url);
      toast("Adressen er kopiert", true);
    } catch {
      toast("Kunne ikke kopiere. Merk adressen og kopier den selv.", false);
    }
  }
</script>

<Card title="Personlige agenter">
  <p class="text-sm opacity-70">
    De som har tilgang til selskapet, kan koble til sin egen Claude, ChatGPT eller en annen agent. Den ser og
    gjør det samme som personen, men kan ikke godkjenne noe og ikke endre hvem som har tilgang. Det den
    henter, sendes til leverandøren av agenten.
  </p>
  <label class="label cursor-pointer justify-start gap-2 whitespace-normal">
    <input
      type="checkbox"
      class="toggle toggle-sm"
      checked={personal.allowed}
      disabled={!canChange}
      onchange={(e) => setAllowed(e.currentTarget)}
    />
    <span>Tillat personlige agenter i dette selskapet</span>
  </label>
  {#if personal.url && personal.allowed}
    <div class="text-sm">
      <p>Legg til denne adressen som en tilkobling («connector») i agenten, og logg inn:</p>
      <div class="flex flex-wrap items-center gap-2 mt-1">
        <code class="font-mono break-all">{personal.url}</code>
        <button class="btn btn-sm btn-outline" onclick={copy}>Kopier adressen</button>
      </div>
    </div>
  {/if}
  {#if personal.agents.length}
    <ul class="divide-y divide-base-200" aria-label="Personlige agenter som har brukt selskapet">
      {#each personal.agents as a (a.integration_id)}
        <li class="py-2">
          <div class="font-medium">{a.name}</div>
          <div class="text-xs opacity-70">
            Brukt siden {formatDate(a.first_used)}, sist {formatDate(a.last_used)}. {a.calls_today} kall i dag.
          </div>
          <div class="text-xs opacity-50 font-mono break-all">{a.client_id}</div>
        </li>
      {/each}
    </ul>
    <p class="text-xs opacity-60">
      Personen kobler fra sin egen agent på profilsiden. Mister personen tilgangen til selskapet, mister agenten den
      samtidig.
    </p>
  {:else}
    <p class="text-sm opacity-70">Ingen personlig agent har brukt selskapet ennå.</p>
  {/if}
</Card>
