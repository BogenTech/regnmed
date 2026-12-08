<script>
  // A thrown error while rendering a section froze it blank with nothing
  // to report (#109: a duplicate {#each} key, Object.entries(undefined)).
  // This turns that into a message the user can read and send us. It
  // catches errors in rendering and effects, not in event handlers.
  // `nokkel` is the address, query included: any change of address clears
  // the error (a reset is a no-op while nothing has failed).
  let { nokkel, children } = $props();

  let nullstill = null;

  $effect(() => {
    nokkel;
    if (nullstill) {
      const reset = nullstill;
      nullstill = null;
      reset();
    }
  });

  function feilet(error, reset) {
    console.error("Seksjonen feilet:", error);
    nullstill = reset;
  }
</script>

<svelte:boundary onerror={feilet}>
  {@render children?.()}

  {#snippet failed(error, reset)}
    <div role="alert" class="alert alert-error items-start">
      <div class="flex flex-col gap-2">
        <p class="font-semibold">Noe gikk galt i denne delen av siden.</p>
        <p class="text-sm">
          Resten av regnmed virker. Prøv igjen, og send oss teksten under om det skjer på nytt.
        </p>
        <code class="text-xs break-all opacity-80">{error?.message ?? String(error)}</code>
        <div class="flex gap-2">
          <button class="btn btn-sm" onclick={() => { nullstill = null; reset(); }}>Prøv igjen</button>
          <button class="btn btn-sm btn-ghost" onclick={() => location.reload()}>Last inn siden på nytt</button>
        </div>
      </div>
    </div>
  {/snippet}
</svelte:boundary>
