<script>
  // Renders whatever lib/dialog.svelte.js was asked (bekreft/skjema).
  // A native <dialog> via showModal() so focus trapping, Esc and the
  // backdrop come from the platform; daisyUI's modal classes style it.
  import { dialog } from "../lib/dialog.svelte.js";

  let el = $state(null);
  // Ids tie the title to the dialog and each label to its field, so a
  // screen reader names both.
  const uid = "dlg" + Math.random().toString(36).slice(2, 8);
  let verdier = $state({});
  // Where the keyboard was before the question: put it back afterwards,
  // so answering a dialog never sends a keyboard user to the page top.
  let forrigeFokus = null;
  function tilbakeFokus() {
    const f = forrigeFokus;
    forrigeFokus = null;
    // After the caller has acted on the answer: it may remove the element.
    setTimeout(() => f?.isConnected && f.focus(), 0);
  }

  $effect(() => {
    const d = dialog.aktiv;
    if (!d || !el) return;
    const v = {};
    for (const f of d.felter ?? []) {
      v[f.navn] = f.type === "checkbox" ? (f.standard ?? false) : (f.standard ?? "");
    }
    verdier = v;
    if (!el.open) {
      forrigeFokus = document.activeElement;
      el.showModal();
    }
  });

  // The single resolution point: an explicit answer nulls `aktiv` before
  // closing, so the close event (Esc, backdrop) only resolves when the
  // dialog closed WITHOUT an answer.
  function ferdig(resultat) {
    const d = dialog.aktiv;
    if (!d) return;
    dialog.aktiv = null;
    el?.close();
    tilbakeFokus();
    d.resolve(resultat);
  }

  function onclose() {
    const d = dialog.aktiv;
    // The event comes a frame late: open again means it is about the
    // dialog before this one.
    if (!d || el.open) return;
    dialog.aktiv = null;
    tilbakeFokus();
    d.resolve(d.type === "bekreft" ? false : null);
  }

  let mangler = $derived.by(() => {
    const d = dialog.aktiv;
    if (!d || d.type !== "skjema") return false;
    return d.felter.some((f) => {
      if (f.valgfri || f.type === "checkbox") return false;
      return String(verdier[f.navn] ?? "").trim() === "";
    });
  });

  function svar() {
    const d = dialog.aktiv;
    if (!d || mangler) return;
    const ut = {};
    for (const f of d.felter) {
      const v = verdier[f.navn];
      ut[f.navn] = typeof v === "string" ? v.trim() : v;
    }
    ferdig(ut);
  }
</script>

<dialog bind:this={el} class="modal" aria-labelledby={uid + "-tittel"} {onclose}>
  {#if dialog.aktiv}
    {@const d = dialog.aktiv}
    <div class="modal-box border border-base-300">
      <h3 id={uid + "-tittel"} class="font-semibold text-lg">{d.tittel}</h3>
      {#if d.type === "bekreft"}
        <p class="py-3 text-sm">{d.melding}</p>
        <div class="modal-action">
          <button class="btn" onclick={() => ferdig(false)}>{d.avbryt}</button>
          <button class="btn {d.farlig ? 'btn-error' : 'btn-primary'}" onclick={() => ferdig(true)}>
            {d.ok}
          </button>
        </div>
      {:else}
        {#if d.melding}
          <p class="py-2 text-sm opacity-70">{d.melding}</p>
        {/if}
        <!-- A form so Enter in a text field answers, like prompt() did. -->
        <form
          onsubmit={(e) => {
            e.preventDefault();
            svar();
          }}
        >
          <div class="flex flex-col gap-3 py-2">
            {#each d.felter as f (f.navn)}
              <div>
                {#if f.type === "checkbox"}
                  <label class="label cursor-pointer justify-start gap-2">
                    <input type="checkbox" class="checkbox" bind:checked={verdier[f.navn]} />
                    <span class="text-sm">{f.etikett}</span>
                  </label>
                {:else}
                  {#if f.etikett}
                    <label for={uid + "-" + f.navn} class="label text-sm mb-1">{f.etikett}</label>
                  {/if}
                  {#if f.type === "select"}
                    <select
                      id={uid + "-" + f.navn}
                      aria-label={f.etikett ? undefined : d.tittel}
                      class="select w-full"
                      aria-describedby={f.hjelp ? uid + "-" + f.navn + "-hjelp" : undefined}
                      bind:value={verdier[f.navn]}
                    >
                      {#each f.valg as [verdi, navn] (verdi)}
                        <option value={verdi}>{navn}</option>
                      {/each}
                    </select>
                  {:else if f.type === "textarea"}
                    <textarea
                      id={uid + "-" + f.navn}
                      aria-label={f.etikett ? undefined : d.tittel}
                      class="textarea w-full"
                      rows="3"
                      aria-describedby={f.hjelp ? uid + "-" + f.navn + "-hjelp" : undefined}
                      bind:value={verdier[f.navn]}
                    ></textarea>
                  {:else}
                    <input
                      id={uid + "-" + f.navn}
                      aria-label={f.etikett ? undefined : d.tittel}
                      type={f.type ?? "text"}
                      class="input w-full"
                      aria-describedby={f.hjelp ? uid + "-" + f.navn + "-hjelp" : undefined}
                      bind:value={verdier[f.navn]}
                    />
                  {/if}
                {/if}
                {#if f.hjelp}
                  <p id={uid + "-" + f.navn + "-hjelp"} class="text-xs opacity-60 mt-1">{f.hjelp}</p>
                {/if}
              </div>
            {/each}
          </div>
          <div class="modal-action">
            <button type="button" class="btn" onclick={() => ferdig(null)}>{d.avbryt}</button>
            <button
              type="submit"
              class="btn {d.farlig ? 'btn-error' : 'btn-primary'}"
              disabled={mangler}
            >
              {d.ok}
            </button>
          </div>
        </form>
      {/if}
    </div>
    <form method="dialog" class="modal-backdrop">
      <button aria-label="Lukk"></button>
    </form>
  {/if}
</dialog>
