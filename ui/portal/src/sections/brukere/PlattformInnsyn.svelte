<script>
  // «Varslet»-kravet fra #57 (docs/auth.md §8): hva leverandørens
  // plattformroller har gjort som angår dette selskapet, lest fra den
  // innsettings-bare loggen. Tomt kort er også et svar — det vises,
  // slik at fraværet av innsyn er synlig, ikke bare innsynet.
  // Støttetilgang (samme §8) står øverst: den når regnskapet, resten gjør ikke.
  import { formatTime } from "../../lib/format.js";
  import Card from "../../components/Card.svelte";
  import SupportAccessList from "../../components/SupportAccessList.svelte";

  // `hvor`: "selskapet" or "byrået" — the same log exists for both.
  // `stotte`: { allowed, entries }, only for a company.
  let { innsyn, hvor = "selskapet", stotte = null, onEnd } = $props();
  // The promise below holds until the company accepts terms that open for
  // support access, or one has been open.
  let kanApnes = $derived(!!stotte && (stotte.allowed || stotte.entries.length > 0));
  let hvorsin = $derived(hvor === "byrået" ? "byråets" : "selskapets");
</script>

{#if kanApnes}
  <Card title="Støttetilgang">
    <p class="text-sm opacity-70 mb-2">
      BogenTech kan åpne regnskapet for å hjelpe dere: bare med en begrunnelse, i høyst 24 timer,
      og dere får alltid e-post om det. De kan lese, uten lønn, til dere ber om mer.
    </p>
    {#if stotte.entries.length}
      <SupportAccessList entries={stotte.entries} {onEnd} />
    {:else}
      <p class="text-sm opacity-70">Ingen har åpnet regnskapet.</p>
    {/if}
  </Card>
{/if}

<Card title="Leverandørtilgang">
  <p class="text-sm opacity-70 mb-2">
    Alt regnmeds støttepersonale gjør som angår {hvor}, blir logget og vist her.
    {#if hvor === "byrået"}
      Støttetilgang til en klients regnskap vises hos klienten, ikke her.
    {:else if !kanApnes}
      Selskapet har ikke åpnet for støttetilgang, så ingen hos regnmed kan lese regnskapet uten at
      dere inviterer dem.
    {/if}
  </p>
  {#if innsyn.length === 0}
    <p class="text-sm opacity-70">Ingen fra regnmed har vært inne i {hvorsin} oppsett.</p>
  {:else}
    <ul class="divide-y divide-base-200 text-sm" aria-label="Leverandørtilgang">
      {#each innsyn as rad, i (i)}
        <li class="py-1.5">
          <span class="tabular-nums">{formatTime(rad.tidspunkt)}</span>, {rad.navn} ({rad.rolle})
          <div class="text-xs opacity-60 font-mono break-all">{rad.method} {rad.path}</div>
        </li>
      {/each}
    </ul>
  {/if}
</Card>
