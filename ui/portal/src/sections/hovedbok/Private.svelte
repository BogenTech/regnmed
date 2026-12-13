<script>
  // Private withdrawals and deposits for a sole proprietor (#97,
  // docs/enk.md). Two steps, like the year-end closing: "Se over" posts
  // and rolls back on the server and shows the lines, then they are
  // posted. Whether a withdrawal carries VAT is asked, never assumed: it
  // depends on what the owner deducted when the goods were bought.
  import { tick } from "svelte";
  import { api, post } from "../../lib/api.js";
  import { kr, oreOrNull, today } from "../../lib/format.js";
  import { harRett } from "../../lib/me.svelte.js";
  import { toast } from "../../lib/toast.svelte.js";
  import LoadError from "../../components/LoadError.svelte";
  import { WITHDRAWAL_VAT, registeredOn, vatCode } from "./privateMath.js";

  let { companyId } = $props();

  const KINDS = [
    ["uttak_penger", "Ta ut penger", "Fra foretakets konto til deg selv. Også privat skatt og private kjøp betalt av foretaket."],
    ["uttak_varer", "Ta ut varer", "Varer fra virksomheten til privat bruk eller private gaver."],
    ["uttak_tjenester", "Ta ut tjenester", "Arbeid virksomheten utfører for deg privat."],
    ["innskudd", "Sett inn penger", "Private penger inn på foretakets konto."],
  ];
  const PRIVATE_NAMES = { 2060: "Privatuttak", 2065: "Privat innskudd" };

  const base = $derived("/companies/" + companyId);
  let canPost = $derived(harRett(companyId, "BILAG_BOKFOR"));
  let chart = $state(null); // { kontoer, standard, registrations }
  let loadError = $state(null);
  let kind = $state("uttak_penger");
  let date = $state(today());
  let amount = $state("");
  let account = $state("1920");
  let description = $state("");
  let taxable = $state(""); // "ja" | "nei" | "" = not answered
  let rate = $state("3");
  let draft = $state(null); // the preview's response
  let submitted = $state(false);
  let busy = $state(false);
  let error = $state("");

  function load() {
    loadError = null;
    Promise.all([api(base + "/accounts"), api(base + "/settings")])
      .then(([a, s]) => {
        chart = { kontoer: a.kontoer || [], standard: a.standard || [], registrations: s.registrering_historikk };
        if (!money.some((k) => k.number === account)) account = money[0]?.number || "";
      })
      .catch((e) => (loadError = e.message));
  }
  $effect(load);

  let money = $derived((chart?.kontoer || []).filter((k) => k.active && k.number.startsWith("19")));
  let inKind = $derived(kind === "uttak_varer" || kind === "uttak_tjenester");
  let registered = $derived(registeredOn(chart?.registrations, date));
  let code = $derived(vatCode({ inKind, registered, taxable, rate }));
  let ore = $derived(amount.trim() ? oreOrNull(amount) : null);
  let problem = $derived(
    !ore || ore <= 0
      ? "Skriv et beløp større enn null"
      : inKind && !description.trim()
        ? "Skriv hva som er tatt ut"
        : !inKind && !account
          ? "Velg kontoen pengene gikk over"
          : code === undefined
            ? "Svar på spørsmålet om mva"
            : null,
  );
  let body = $derived({
    type: kind,
    dato: date,
    belop_ore: ore,
    pengekonto: inKind ? null : account,
    vat_code: code ?? null,
    beskrivelse: description.trim(),
  });

  // Goods and services are asked different VAT questions, so an answer to
  // one is never the answer to the other.
  function askVatAgain() {
    taxable = "";
    rate = "3";
  }

  // The lines on screen always belong to what the form says now.
  $effect(() => {
    void JSON.stringify(body);
    draft = null;
    error = "";
  });

  const nameOf = (nr) =>
    [...chart.kontoer, ...chart.standard].find((k) => k.number === nr)?.name || PRIVATE_NAMES[nr] || "";

  async function review(event) {
    event.preventDefault();
    submitted = true;
    if (problem || busy) return;
    busy = true;
    error = "";
    try {
      draft = await post(base + "/owner-equity?preview=true", body);
      await tick();
      document.getElementById("privat-utkast")?.focus();
    } catch (e) {
      error = e.message;
    } finally {
      busy = false;
    }
  }

  async function book() {
    if (busy) return;
    busy = true;
    try {
      const r = await post(base + "/owner-equity", body);
      toast("Bokført som bilag " + r.voucher, true);
      location.hash = "#/c/" + companyId + "/hovedbok/" + r.voucher_id;
    } catch (e) {
      draft = null;
      error = e.message;
      busy = false;
    }
  }
</script>

{#if !canPost}
  <p class="opacity-70">Du har ikke tilgang til å bokføre.</p>
{:else if loadError}
  <LoadError error={loadError} retry={load} />
{:else if !chart}
  <span class="loading loading-spinner loading-sm" role="status" aria-label="Henter kontoene"></span>
{:else}
  <form class="card border border-base-300 bg-base-100 max-w-3xl" novalidate onsubmit={review}>
    <div class="card-body gap-4">
      <p class="text-sm opacity-70">
        I et enkeltpersonforetak får du ikke lønn. Det du tar ut og setter inn føres mot egenkapitalen, ikke som en kostnad.
        Summen ser du under
        <a class="link" href={"#/c/" + companyId + "/rapporter/egenkapital"}>Egenkapital</a>.
      </p>

      <fieldset>
        <legend class="font-semibold mb-2">Hva vil du føre?</legend>
        <div class="grid gap-2 sm:grid-cols-2">
          {#each KINDS as [key, label, help] (key)}
            <label class="flex gap-3 items-start cursor-pointer border rounded-box p-3 {kind === key ? 'border-primary' : 'border-base-300'}">
              <input type="radio" class="radio radio-sm mt-0.5" name="privat-type" value={key} bind:group={kind} onchange={askVatAgain} />
              <span>
                <span class="block font-medium">{label}</span>
                <span class="block text-sm opacity-70">{help}</span>
              </span>
            </label>
          {/each}
        </div>
      </fieldset>

      <div class="grid gap-3 sm:grid-cols-2">
        <div class="fieldset py-0">
          <label class="fieldset-legend pt-0" for="privat-dato">Dato</label>
          <input id="privat-dato" type="date" class="input w-full" max={today()} bind:value={date} />
        </div>
        <div class="fieldset py-0">
          <label class="fieldset-legend pt-0" for="privat-belop">{inKind ? "Virkelig verdi uten mva (kr)" : "Beløp (kr)"}</label>
          <input
            id="privat-belop"
            class="input w-full text-right"
            inputmode="decimal"
            autocomplete="off"
            aria-describedby={inKind ? "privat-belop-hjelp" : undefined}
            bind:value={amount}
          />
          {#if inKind}
            <p id="privat-belop-hjelp" class="label whitespace-normal">
              Prisen en kunde ville betalt, ikke det det kostet deg (mval. § 4-9).
            </p>
          {/if}
        </div>
        {#if !inKind}
          <div class="fieldset py-0">
            <label class="fieldset-legend pt-0" for="privat-konto">
              {kind === "innskudd" ? "Inn på konto" : "Fra konto"}
            </label>
            <select id="privat-konto" class="select w-full" bind:value={account}>
              {#each money as k (k.number)}<option value={k.number}>{k.number} {k.name}</option>{/each}
            </select>
          </div>
        {/if}
        <div class="fieldset py-0 {inKind ? 'sm:col-span-2' : ''}">
          <label class="fieldset-legend pt-0" for="privat-tekst">
            {inKind ? "Hva er tatt ut, og hvor mye?" : "Tekst (valgfritt)"}
          </label>
          <input
            id="privat-tekst"
            class="input w-full"
            placeholder={kind === "uttak_varer" ? "F.eks. 2 lamper, modell Nord" : kind === "uttak_tjenester" ? "F.eks. 6 timer maling, egen bolig" : ""}
            bind:value={description}
          />
        </div>
      </div>

      {#if inKind && registered}
        <fieldset>
          <legend class="font-semibold mb-1">
            {kind === "uttak_varer" ? "Hadde du rett til fradrag for mva da du kjøpte varene?" : "Selger du denne tjenesten med mva?"}
          </legend>
          <p class="text-sm opacity-70 mb-2">
            {#if kind === "uttak_varer"}
              Da skal uttaket ha mva. Svar ja også hvis varene var fritatt for mva da du kjøpte dem (mval. § 3-21).
            {:else}
              Tjenester til privat bruk skal ha mva som om du solgte dem til en kunde (mval. § 3-22).
            {/if}
          </p>
          <div class="flex flex-wrap items-center gap-2">
            {#each [["ja", "Ja"], ["nei", kind === "uttak_varer" ? "Nei" : "Nei, den er unntatt fra mva"]] as [key, label] (key)}
              <label class="flex items-center gap-2 cursor-pointer border rounded-box px-3 py-2 {taxable === key ? 'border-primary' : 'border-base-300'}">
                <input type="radio" class="radio radio-sm" name="privat-mva" value={key} bind:group={taxable} />
                <span class="text-sm">{label}</span>
              </label>
            {/each}
            {#if taxable === "ja"}
              <label class="flex items-center gap-2 text-sm">
                Sats
                <select class="select w-auto" bind:value={rate}>
                  {#each WITHDRAWAL_VAT as [value, label] (value)}<option {value}>{label}</option>{/each}
                </select>
              </label>
            {/if}
          </div>
        </fieldset>
      {/if}

      {#if submitted && problem}<p class="text-error text-sm" role="alert">{problem}</p>{/if}
      {#if error}<p class="text-error text-sm" role="alert">{error}</p>{/if}

      {#if draft}
        <section
          id="privat-utkast"
          tabindex="-1"
          aria-label="Bilaget som blir bokført"
          class="border border-base-300 rounded-box p-3 focus:outline-none"
        >
          <p class="font-medium mb-1">Dette bokføres</p>
          <table class="table table-sm">
            <thead>
              <tr><th scope="col">Konto</th><th scope="col" class="text-right">Debet</th><th scope="col" class="text-right">Kredit</th></tr>
            </thead>
            <tbody>
              {#each draft.linjer as l, i (i)}
                <tr>
                  <td><span class="font-mono">{l.konto}</span> {nameOf(l.konto)}</td>
                  <td class="text-right tabular-nums whitespace-nowrap">{l.belop_ore > 0 ? kr(l.belop_ore) : ""}</td>
                  <td class="text-right tabular-nums whitespace-nowrap">{l.belop_ore < 0 ? kr(-l.belop_ore) : ""}</td>
                </tr>
              {/each}
            </tbody>
          </table>
          <div class="flex flex-wrap gap-2 mt-3">
            <button type="button" class="btn btn-primary" disabled={busy} onclick={book}>
              {#if busy}<span class="loading loading-spinner loading-sm"></span>{/if}
              Bokfør
            </button>
            <button type="button" class="btn btn-ghost" disabled={busy} onclick={() => (draft = null)}>Endre</button>
          </div>
        </section>
      {:else}
        <button class="btn btn-primary w-fit" type="submit" disabled={busy}>
          {#if busy}<span class="loading loading-spinner loading-sm"></span>{/if}
          Se over
        </button>
      {/if}
    </div>
  </form>
{/if}
