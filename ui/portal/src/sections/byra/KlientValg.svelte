<script>
  // Which clients an ansatt works with: all of them, also the ones that
  // come later, or only the ticked ones. Used for a member and for an
  // invitation.
  let { klienter, alle = $bindable(true), valgte = $bindable([]), hvem } = $props();

  const id = $props.id();
  let sok = $state("");
  const viste = $derived(
    klienter.filter((e) => e.company.toLowerCase().includes(sok.trim().toLowerCase())),
  );

  // Not bind:group: it forgets the ticked clients the search hides.
  function velg(company, paa) {
    valgte = valgte.filter((x) => x !== company);
    if (paa) valgte.push(company);
  }
</script>

<fieldset>
  <legend class="fieldset-legend">Klienter {hvem} arbeider med</legend>
  <label class="flex gap-2 items-center py-1 cursor-pointer">
    <input type="radio" class="radio radio-sm" name={id} value={true} bind:group={alle} />
    Alle klienter, også nye
  </label>
  <label class="flex gap-2 items-center py-1 cursor-pointer">
    <input type="radio" class="radio radio-sm" name={id} value={false} bind:group={alle} />
    Bare de jeg velger
  </label>
  {#if !alle}
    {#if klienter.length > 8}
      <input
        class="input input-sm w-full max-w-xs mt-1"
        type="search"
        placeholder="Søk i klientene"
        aria-label="Søk i klientene"
        bind:value={sok}
      />
    {/if}
    <ul class="mt-1 pl-6 max-h-64 overflow-y-auto">
      {#each viste as e (e.company_id)}
        <li>
          <label class="flex gap-2 items-center py-1 cursor-pointer">
            <input
              type="checkbox"
              class="checkbox checkbox-sm"
              checked={valgte.includes(e.company_id)}
              onchange={(event) => velg(e.company_id, event.currentTarget.checked)}
            />
            {e.company}
          </label>
        </li>
      {:else}
        <li class="text-sm opacity-70 py-1">
          {klienter.length ? "Ingen klienter passer med søket." : "Byrået har ingen klienter ennå."}
        </li>
      {/each}
    </ul>
    <p class="text-xs opacity-70 mt-1">{valgte.length} valgt. Nye klienter må legges til her.</p>
  {/if}
</fieldset>
