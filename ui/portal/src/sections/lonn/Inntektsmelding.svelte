<script>
  // Inntektsmelding til Nav (docs/inntektsmelding.md, #184): bare
  // forhåndsvisningen av månedsinntekten etter folketrygdloven § 8-28,
  // regnet av regnmeds egne lønnslinjer. Innsending er ikke bygget —
  // meldingen sendes på nav.no. Vises bare for LONN_KJOR: en revisor
  // leser lønn, men skal ikke vite hvem som er syk.
  import { api } from "../../lib/api.js";
  import { kr, formatDate } from "../../lib/format.js";
  import Card from "../../components/Card.svelte";

  let { companyId, ansatte } = $props();

  const AARSAK = {
    Nyansatt: "Nyansatt i perioden",
    VarigLoennsendring: "Varig lønnsendring",
  };

  let ansattId = $state("");
  let dato = $state("");
  let svar = $state(null);
  let feil = $state(null);
  let arbeider = $state(false);

  // Et svar for en annen ansatt eller dato skal ikke stå igjen.
  $effect(() => {
    ansattId;
    dato;
    svar = null;
    feil = null;
  });

  let aktive = $derived(ansatte.filter((a) => !a.ansatt_til || a.ansatt_til >= dato));
  // En ansatt datoen filtrerte bort skal ikke regnes for i det skjulte.
  $effect(() => {
    if (ansattId && !aktive.some((a) => a.id === ansattId)) ansattId = "";
  });

  async function beregn(e) {
    e.preventDefault();
    arbeider = true;
    feil = null;
    const [id, d] = [ansattId, dato];
    try {
      const r = await api(
        "/companies/" + companyId + "/employees/" + id +
          "/income-report?inntektsdato=" + encodeURIComponent(d),
      );
      // Et svar for valg som er endret underveis, vises ikke.
      if (id === ansattId && d === dato) svar = r;
    } catch (error) {
      if (id === ansattId && d === dato) feil = error.message;
    } finally {
      arbeider = false;
    }
  }

  function aarsak(a) {
    const navn = AARSAK[a.aarsak] ?? a.aarsak;
    return a.gjelderFra ? navn + " fra " + formatDate(a.gjelderFra) : navn;
  }
</script>

<Card title="Inntektsmelding til Nav">
  <p class="text-sm opacity-70 mb-2">
    Beregnet månedsinntekt (folketrygdloven § 8-28): snittet av fastlønn og timelønn utbetalt de
    tre kalendermånedene før første fraværsdag. Bare en forhåndsvisning — inntektsmeldingen
    sendes foreløpig på nav.no.
  </p>
  <form class="flex flex-wrap items-end gap-2 mb-3" onsubmit={beregn}>
    <label class="flex flex-col gap-1 text-sm">
      Ansatt
      <select class="select select-sm" bind:value={ansattId} required>
        <option value="" disabled>Velg ansatt</option>
        {#each aktive as a (a.id)}
          <option value={a.id}>{a.navn}</option>
        {/each}
      </select>
    </label>
    <label class="flex flex-col gap-1 text-sm">
      Første fraværsdag (inntektsdato)
      <input type="date" class="input input-sm" bind:value={dato} required />
    </label>
    <button class="btn btn-sm btn-primary" disabled={arbeider}>
      {#if arbeider}<span class="loading loading-spinner loading-xs"></span>{/if}
      Beregn
    </button>
  </form>
  {#if feil}
    <div role="alert" class="alert alert-error alert-soft text-sm">{feil}</div>
  {:else if svar}
    <div class="overflow-x-auto">
      <table class="table table-sm">
        <thead><tr><th>Utbetalt i</th><th class="text-right">Fastlønn og timelønn</th></tr></thead>
        <tbody>
          {#each svar.maneder as m (m.maned)}
            <tr>
              <td>{m.maned}</td>
              <td class="text-right">
                {#if m.belop_ore === null}
                  <span class="opacity-60">ingen lønnskjøring i regnmed</span>
                {:else}
                  {kr(m.belop_ore)}
                {/if}
              </td>
            </tr>
          {/each}
          <tr class="font-semibold">
            <td>Beregnet månedsinntekt (sum / 3)</td>
            <td class="text-right">{kr(svar.gjennomsnitt_ore)}</td>
          </tr>
        </tbody>
      </table>
    </div>
    {#if svar.maneder.some((m) => m.belop_ore === null)}
      <p class="text-xs opacity-70 mt-1">
        En måned uten lønnskjøring i regnmed teller som null. Ble lønnen kjørt i et annet system, er
        tallet for lavt — Nav sammenligner med det som er rapportert i a-ordningen.
      </p>
    {/if}
    {#if svar.endringsaarsaker.length}
      <p class="text-sm mt-2">
        Kan gi grunn til å avvike fra snittet: {svar.endringsaarsaker.map(aarsak).join(", ")}. Beløpet
        må da justeres for hånd.
      </p>
    {/if}
  {/if}
</Card>
