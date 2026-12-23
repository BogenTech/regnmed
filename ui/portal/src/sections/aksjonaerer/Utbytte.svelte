<script>
  // Utbytte: ett vedtak, ikke ett beløp per eier — den enkeltes del er
  // aksjene på beslutningsdatoen ganger utbytte per aksje. Registering it
  // posts a voucher (2050 → 2800), so it is two steps: the server works
  // out each owner's part with ?preview=true (and tries the posting
  // without keeping it), the person sees the total, and only then posts.
  // The confirm carries the previewed total and is refused if the book
  // changed in between.
  //
  // avsatt: dividends a closing set aside that await the decision. An
  // ordinary dividend adopts one, and only the difference is booked.
  import { tick } from "svelte";
  import { post } from "../../lib/api.js";
  import { formatDate, kr, oreOrNull, today } from "../../lib/format.js";
  import { toast } from "../../lib/toast.svelte.js";
  import Card from "../../components/Card.svelte";

  let { companyId, utbytte, avsatt, kanSkrive, onChanged } = $props();

  let dato = $state(today());
  let perAksje = $state("");
  let valgtType = $state(null); // null = the suggestion below
  let forslag = $state(null);
  let lagrer = $state(false);

  const TYPER = {
    ordinary: "Ordinært utbytte",
    additional: "Tilleggsutbytte",
    extraordinary: "Ekstraordinært utbytte",
  };
  let venter = $derived(avsatt.find((a) => a.ar === Number(dato.slice(0, 4)) - 1));
  let type = $derived(valgtType ?? (venter ? "ordinary" : "additional"));

  const fokus = async (id) => (await tick(), document.getElementById(id)?.focus());

  async function seOver(event) {
    event.preventDefault();
    const ore = oreOrNull(perAksje);
    if (ore == null || ore < 0 || (ore === 0 && type !== "ordinary"))
      return toast("Skriv inn utbytte per aksje i kroner, for eksempel 500", false);
    const body = { besluttet_dato: dato, per_aksje_ore: ore, kind: type };
    try {
      const svar = await post("/companies/" + companyId + "/dividends?preview=true", body);
      forslag = { body, svar };
      fokus("utbytte-oversikt");
    } catch (error) {
      toast(error.message, false);
    }
  }

  async function bokfor() {
    if (lagrer || !forslag) return;
    lagrer = true;
    try {
      const svar = await post("/companies/" + companyId + "/dividends", {
        ...forslag.body,
        forventet_totalt_ore: forslag.svar.totalt_ore,
      });
      toast(svar.totalt_ore ? "Utbyttet er registrert: " + kr(svar.totalt_ore) + " kr" : "Vedtaket er registrert", true);
      forslag = valgtType = null;
      perAksje = "";
      dato = today();
      await onChanged();
      fokus("utbytte-per-aksje");
    } catch (error) {
      toast(error.message, false);
    } finally {
      lagrer = false;
    }
  }

  function endre() {
    forslag = null;
    fokus("utbytte-per-aksje");
  }
</script>

<Card title="Utbytte">
  <p class="text-sm opacity-70 mb-2">
    Hver eier får antall aksjer på vedtaksdatoen ganger utbytte per aksje. Vedtaket bokføres fra
    annen egenkapital (2050) til skyldig utbytte (2800). Utbytte årsregnskapet alt har satt av,
    bokføres ikke en gang til.
  </p>
  {#each avsatt as a (a.ar)}
    <p class="alert alert-info alert-soft text-sm py-2 mb-2" role="note">
      Regnskapet for {a.ar} har satt av {kr(a.belop_ore)} kr. Registrer vedtaket når generalforsamlingen
      i {a.ar + 1} har behandlet det. Vedtok den ikke noe utbytte, skriver du 0 per aksje.
    </p>
  {/each}
  {#if utbytte.length}
    <ul class="divide-y divide-base-200 text-sm">
      {#each utbytte as u (u.id)}
        <li class="py-2 flex gap-3">
          <span class="whitespace-nowrap w-20 shrink-0">{formatDate(u.besluttet_dato)}</span>
          <div class="min-w-0 flex-1">
            <div>
              {u.per_aksje_ore ? TYPER[u.kind] + ", " + kr(u.per_aksje_ore) + " kr per aksje" : "Foreslått utbytte ble ikke vedtatt"}
            </div>
            <div class="text-xs opacity-60">Registrert av {u.created_by}</div>
          </div>
          <span class="whitespace-nowrap text-right">{kr(u.totalt_ore)} kr</span>
        </li>
      {/each}
    </ul>
  {:else}
    <p class="text-sm opacity-70">Ingen utbyttevedtak registrert.</p>
  {/if}

  {#if kanSkrive}
    <h3 class="font-semibold mt-4">Nytt utbyttevedtak</h3>
    <form class="flex flex-wrap gap-x-3 gap-y-1 items-end text-sm" onsubmit={seOver}>
      <label class="fieldset py-0">
        <span class="fieldset-legend">Vedtatt</span>
        <input
          type="date"
          class="input input-sm"
          required
          bind:value={dato}
          oninput={() => (forslag = null)}
        />
      </label>
      <label class="fieldset py-0">
        <span class="fieldset-legend">Type</span>
        <select
          class="select select-sm w-52"
          value={type}
          onchange={(e) => ((valgtType = e.currentTarget.value), (forslag = null))}
        >
          {#each Object.entries(TYPER) as [verdi, navn] (verdi)}
            <option value={verdi} disabled={verdi === "ordinary" && !venter}>{navn}</option>
          {/each}
        </select>
      </label>
      <label class="fieldset py-0">
        <span class="fieldset-legend">Utbytte per aksje (kr)</span>
        <input
          id="utbytte-per-aksje"
          class="input input-sm w-32"
          inputmode="decimal"
          required
          bind:value={perAksje}
          oninput={() => (forslag = null)}
        />
      </label>
      <button class="btn btn-sm mb-1">Se over</button>
    </form>
    {#if forslag}
      {@const s = forslag.svar}
      <div
        id="utbytte-oversikt"
        tabindex="-1"
        role="region"
        aria-label="Oversikt over utbyttet"
        class="mt-3 p-3 rounded-box bg-base-200 text-sm"
      >
        <h3 class="font-semibold mb-1">
          {#if s.totalt_ore}
            {TYPER[s.kind]} vedtatt {formatDate(forslag.body.besluttet_dato)}, {kr(
              forslag.body.per_aksje_ore,
            )} kr per aksje
          {:else}
            Foreslått utbytte ikke vedtatt {formatDate(forslag.body.besluttet_dato)}
          {/if}
        </h3>
        <ul class="mb-2">
          {#each s.totalt_ore ? s.fordeling : [] as f, i (i)}
            <li class="flex gap-2">
              <span class="min-w-0 flex-1 truncate">{f.navn}</span>
              <span class="whitespace-nowrap opacity-60"
                >{f.antall_aksjer.toLocaleString("nb-NO")} aksjer</span
              >
              <span class="whitespace-nowrap w-28 text-right">{kr(f.belop_ore)} kr</span>
            </li>
          {/each}
        </ul>
        <p>
          Totalt <span class="font-medium">{kr(s.totalt_ore)} kr</span>.
          {#if s.kind !== "ordinary"}
            Beløpet bokføres fra konto 2050 til 2800.
          {:else if s.bokfores_ore === 0}
            Beløpet er alt satt av i årsregnskapet, så ingenting mer bokføres.
          {:else if s.bokfores_ore > 0}
            Resten er alt satt av i årsregnskapet; {kr(s.bokfores_ore)} kr bokføres fra konto 2050 til 2800.
          {:else}
            Det er {kr(-s.bokfores_ore)} kr mindre enn avsatt; forskjellen bokføres tilbake fra konto 2800
            til 2050.
          {/if}
        </p>
        <div class="flex gap-2 mt-2">
          <button class="btn btn-sm btn-primary" disabled={lagrer} onclick={bokfor}>
            {s.bokfores_ore ? "Registrer og bokfør" : "Registrer vedtaket"}
          </button>
          <button class="btn btn-sm btn-ghost" onclick={endre}>Endre</button>
        </div>
      </div>
    {/if}
  {/if}
</Card>
