<script>
  // Logo og dokumentinnstillinger (#93). Tekstene og forfallet er
  // FORSLAG: skjemaene fyller dem inn, og dokumentet får det brukeren
  // lot stå. En endring her rører derfor aldri et dokument som alt er
  // skrevet, og en utstedt faktura har sin egen kopi av logoen.
  import { untrack } from "svelte";
  import { api, request, send } from "../../lib/api.js";
  import { harRett } from "../../lib/me.svelte.js";
  import { toast } from "../../lib/toast.svelte.js";
  import Card from "../../components/Card.svelte";

  let { companyId, settings, onDone = () => {} } = $props();

  let kanEndre = $derived(harRett(companyId, "SELSKAP_ADMIN"));

  let forfallDager = $state(untrack(() => settings.forfall_dager ?? 14));
  let fakturatekst = $state(untrack(() => settings.fakturatekst || ""));
  let tilbudstekst = $state(untrack(() => settings.tilbudstekst || ""));
  let eposttekst = $state(untrack(() => settings.eposttekst || ""));

  let lagrer = $state(false);
  let melding = $state(null);

  // The logo is fetched as an image, not JSON, and shown from a blob URL.
  let logoUrl = $state(null);
  let logoMelding = $state(null);
  let lasterOpp = $state(false);

  async function hentLogo() {
    if (logoUrl) URL.revokeObjectURL(logoUrl);
    logoUrl = null;
    try {
      const response = await request("/companies/" + companyId + "/settings/logo", {});
      logoUrl = URL.createObjectURL(await response.blob());
    } catch (error) {
      if (error.status !== 404) logoMelding = { ok: false, tekst: error.message };
    }
  }

  // Once, on mount: hentLogo reads logoUrl, which must not become a
  // dependency of this effect.
  $effect(() => {
    untrack(() => settings.har_logo && hentLogo());
    return () => logoUrl && URL.revokeObjectURL(logoUrl);
  });

  async function lastOpp(event) {
    const fil = event.currentTarget.files?.[0];
    event.currentTarget.value = "";
    if (!fil || lasterOpp) return;
    lasterOpp = true;
    logoMelding = null;
    try {
      await api("/companies/" + companyId + "/settings/logo", {
        method: "PUT",
        headers: { "content-type": fil.type || "application/octet-stream" },
        body: fil,
      });
      await hentLogo();
      logoMelding = { ok: true, tekst: "Logoen er lagret. Nye dokumenter får den." };
      onDone();
    } catch (error) {
      logoMelding = { ok: false, tekst: error.message };
    } finally {
      lasterOpp = false;
    }
  }

  async function fjernLogo() {
    logoMelding = null;
    try {
      await send("DELETE", "/companies/" + companyId + "/settings/logo");
      if (logoUrl) URL.revokeObjectURL(logoUrl);
      logoUrl = null;
      logoMelding = { ok: true, tekst: "Logoen er fjernet. Utstedte fakturaer beholder sin." };
      onDone();
    } catch (error) {
      logoMelding = { ok: false, tekst: error.message };
    }
  }

  async function save(event) {
    event.preventDefault();
    if (lagrer) return;
    lagrer = true;
    melding = null;
    try {
      await send("PUT", "/companies/" + companyId + "/settings", {
        forfall_dager: Number(forfallDager),
        fakturatekst,
        tilbudstekst,
        eposttekst,
      });
      melding = { ok: true, tekst: "Lagret." };
      toast("Dokumentinnstillinger lagret", true);
      onDone();
    } catch (error) {
      melding = { ok: false, tekst: error.message };
    } finally {
      lagrer = false;
    }
  }
</script>

<Card title="Logo og dokumenttekster">
  <p class="text-sm opacity-70 mb-2">
    Logoen trykkes øverst på faktura, tilbud og ordrebekreftelse. Tekstene og forfallet fylles
    inn som forslag når du lager et dokument, og kan endres der. En ordre får teksten fra
    tilbudet kunden godtok.
  </p>

  <div class="flex flex-wrap items-center gap-3 mb-3">
    <div
      class="w-40 h-10 flex items-center justify-start border border-base-300 rounded-box px-2 bg-white"
    >
      {#if logoUrl}
        <img src={logoUrl} alt="Selskapets logo" class="max-h-8 max-w-36 object-contain" />
      {:else}
        <span class="text-xs text-black/60">Ingen logo</span>
      {/if}
    </div>
    {#if kanEndre}
      <label class="btn btn-sm" class:btn-disabled={lasterOpp}>
        {#if lasterOpp}<span class="loading loading-spinner loading-xs"></span>{/if}
        {logoUrl ? "Bytt logo" : "Last opp logo"}
        <input
          type="file"
          class="sr-only"
          accept="image/png,image/jpeg"
          onchange={lastOpp}
          disabled={lasterOpp}
        />
      </label>
      {#if logoUrl}
        <button type="button" class="btn btn-sm btn-ghost" onclick={fjernLogo}>Fjern</button>
      {/if}
    {/if}
    <span role="status" class="text-sm {logoMelding?.ok ? 'text-success' : 'text-error'}">
      {logoMelding?.tekst ?? ""}
    </span>
  </div>
  <p class="text-xs opacity-60 mb-3">
    PNG eller JPEG, høyst 2 MB og 512 kB i PDF-en. Gjennomsiktig bakgrunn blir hvit. En utstedt faktura beholder
    logoen den ble utstedt med.
  </p>

  <form class="grid gap-1 max-w-xl" onsubmit={save}>
    <fieldset class="fieldset py-0" disabled={!kanEndre}>
      <legend class="fieldset-legend">Forfall på nye fakturaer (dager)</legend>
      <input class="input input-sm w-24" type="number" min="0" max="365" bind:value={forfallDager} />
    </fieldset>
    <fieldset class="fieldset py-0" disabled={!kanEndre}>
      <legend class="fieldset-legend">Tekst på faktura</legend>
      <textarea
        class="textarea textarea-sm w-full"
        rows="2"
        maxlength="2000"
        placeholder="F.eks. betalingsbetingelser eller leveringsvilkår"
        bind:value={fakturatekst}
      ></textarea>
    </fieldset>
    <fieldset class="fieldset py-0" disabled={!kanEndre}>
      <legend class="fieldset-legend">Tekst på tilbud</legend>
      <textarea
        class="textarea textarea-sm w-full"
        rows="2"
        maxlength="2000"
        placeholder="F.eks. hvor lenge tilbudet gjelder"
        bind:value={tilbudstekst}
      ></textarea>
    </fieldset>
    <fieldset class="fieldset py-0" disabled={!kanEndre}>
      <legend class="fieldset-legend">Tekst i e-posten med fakturaen</legend>
      <textarea
        class="textarea textarea-sm w-full"
        rows="2"
        maxlength="2000"
        placeholder="Kommer over hilsenen i hver faktura som sendes på e-post"
        bind:value={eposttekst}
      ></textarea>
    </fieldset>
    {#if kanEndre}
      <div class="flex flex-wrap items-center gap-3 mt-2">
        <button class="btn btn-sm btn-primary" disabled={lagrer}>
          {#if lagrer}<span class="loading loading-spinner loading-xs"></span>{/if}
          Lagre
        </button>
        <span role="status" class="text-sm {melding?.ok ? 'text-success' : 'text-error'}">
          {melding?.tekst ?? ""}
        </span>
      </div>
    {/if}
  </form>
</Card>
