<script>
  // Justering av inngående mva for kapitalvarer (mval. kap. 9, #86).
  // The oppstilling FMVA § 9-1-2 requires, per capital good and year,
  // derived on the server from the register and the deduction share
  // recorded per year. Postings go in two steps like the disposal: the
  // server does the whole thing with ?preview=true and rolls it back, the
  // person sees the amounts, then confirms.
  import { api, post } from "../../lib/api.js";
  import { formatDate, kr, oreOrNull, today } from "../../lib/format.js";
  import { toast } from "../../lib/toast.svelte.js";
  import Card from "../../components/Card.svelte";
  import LoadError from "../../components/LoadError.svelte";
  import { justeringTekst, prosentBp } from "./anlegg.js";

  let { companyId, assets, kanSkrive, versjon } = $props();

  let goods = $state(null); // null = loading, { error } = failed
  const base = () => "/companies/" + companyId;

  async function last() {
    const id = companyId;
    try {
      const svar = await api(base() + "/capital-goods");
      if (id === companyId) goods = svar.kapitalvarer;
    } catch (error) {
      if (id === companyId) goods = { error: error.message };
    }
  }

  $effect(() => {
    companyId;
    versjon;
    goods = null;
    last();
  });

  const pst = (bp) => (bp == null ? "–" : (bp / 100).toLocaleString("nb-NO") + " %");
  const kandidater = $derived(
    Array.isArray(goods)
      ? assets.filter((a) => !a.avhendet_dato && !goods.some((g) => g.asset_id === a.asset_id))
      : [],
  );

  // Registering a capital good.
  let ny = $state({ asset: "", type: "driftsmiddel", mva: "", fradrag: "100", start: "" });
  async function registrer(event) {
    event.preventDefault();
    const mva = oreOrNull(ny.mva);
    const bp = prosentBp(ny.fradrag);
    if (!ny.asset) return toast("Velg driftsmidlet", false);
    if (mva == null || mva <= 0) return toast("Inngående mva må være et beløp i kroner", false);
    if (bp == null) return toast("Fradragsandelen må være en prosent mellom 0 og 100", false);
    try {
      await post(base() + "/assets/" + ny.asset + "/capital-good", {
        type: ny.type,
        mva_ore: mva,
        fradrag_bp: bp,
        startdato: ny.start || null,
      });
      toast("Registrert som kapitalvare", true);
      ny = { asset: "", type: "driftsmiddel", mva: "", fradrag: "100", start: "" };
      await last();
    } catch (error) {
      toast(error.message, false);
    }
  }

  // The deduction share for one year.
  let bruk = $state({});
  async function lagreBruk(g, event) {
    event.preventDefault();
    const f = bruk[g.id] || {};
    const bp = prosentBp(f.fradrag);
    if (bp == null) return toast("Fradragsandelen må være en prosent mellom 0 og 100", false);
    try {
      await post(base() + "/capital-goods/" + g.id + "/use", {
        ar: Number(f.ar || g.ar[0].ar),
        fradrag_bp: bp,
        notat: f.notat || "",
      });
      bruk[g.id] = {};
      await last();
    } catch (error) {
      toast(error.message, false);
    }
  }

  // Annual adjustment for every capital good, dated 31 December.
  let ar = $state(new Date().getFullYear() - (new Date().getMonth() < 2 ? 1 : 0));
  let arsforslag = $state(null);
  async function seOverAr() {
    try {
      arsforslag = {
        ar,
        svar: await post(base() + "/capital-goods/adjust?preview=true", { ar }),
      };
    } catch (error) {
      toast(error.message, false);
    }
  }
  async function bokforAr() {
    try {
      const svar = await post(base() + "/capital-goods/adjust", { ar: arsforslag.ar });
      toast(svar.justeringer.length + " justering(er) bokført for " + arsforslag.ar, true);
      arsforslag = null;
      await last();
    } catch (error) {
      toast(error.message, false);
    }
  }

  // Samlet justering on a sale, transfer or cessation.
  let samlet = $state(null); // { g, hendelse, dato, vederlag, forslag }
  async function seOverSamlet(event) {
    event.preventDefault();
    const s = samlet;
    const body = { hendelse: s.hendelse, dato: s.dato };
    if (s.hendelse === "salg") {
      const v = oreOrNull(s.vederlag);
      if (v == null || v < 0) return toast("Oppgi vederlaget uten mva i kroner", false);
      body.vederlag_ore = v;
    }
    try {
      const svar = await post(
        base() + "/capital-goods/" + s.g.id + "/lump-sum?preview=true",
        body,
      );
      samlet = { ...s, forslag: { body, svar } };
    } catch (error) {
      toast(error.message, false);
    }
  }
  async function bokforSamlet() {
    try {
      const svar = await post(
        base() + "/capital-goods/" + samlet.g.id + "/lump-sum",
        samlet.forslag.body,
      );
      toast(
        "Samlet justering registrert" + (svar.voucher ? ", bilag " + svar.voucher : ""),
        true,
      );
      samlet = null;
      await last();
    } catch (error) {
      toast(error.message, false);
    }
  }
</script>

<Card title="Kapitalvarer (justering av inngående mva)">
  <p class="text-sm opacity-70">
    Driftsmidler med minst 50 000 kr i inngående mva og bygg med minst 100 000 kr. Endres
    fradragsandelen med 10 prosentpoeng eller mer, justeres en femdel (bygg: en tidel) av mva-en
    per år (mval. §§ 9-1 til 9-5).
  </p>

  {#if !goods}
    <span class="loading loading-spinner loading-sm" aria-label="Laster kapitalvarene"></span>
  {:else if goods.error}
    <LoadError error={goods.error} retry={last} />
  {:else}
    {#each goods as g (g.id)}
      <section class="mt-3 border-t border-base-200 pt-3 text-sm" aria-label={g.navn}>
        <div class="font-medium">
          {g.navn}
          <span class="font-normal opacity-70">
            {g.type === "fast_eiendom" ? "fast eiendom" : "driftsmiddel"}, {g.startdato.slice(0, 4)}–{g.siste_ar}
          </span>
        </div>
        <p class="opacity-70">
          Kostpris uten mva {kr(g.kostpris_uten_mva_ore)} kr · mva {kr(g.mva_ore)} kr · fradragsført
          {kr(g.fradragsfort_ore)} kr ({pst(g.fradrag_bp)})
        </p>
        {#if g.mangler_samlet_justering}
          <p class="text-warning-content bg-warning/20 rounded px-2 py-1 my-1">
            Driftsmidlet er avhendet i justeringsperioden. Bokfør samlet justering.
          </p>
        {/if}
        <table class="table table-xs mt-1 w-auto">
          <thead><tr><th>År</th><th>Fradrag</th><th class="text-right">Justering</th><th>Bilag</th></tr></thead>
          <tbody>
            {#each g.ar as y (y.ar)}
              <tr>
                <td>{y.ar}</td>
                <td>{y.samlet ? "samlet" : pst(y.fradrag_bp)}</td>
                <td class="text-right tabular-nums">{y.samlet ? "" : kr(y.justering_ore)}</td>
                <td>{y.voucher || ""}</td>
              </tr>
            {/each}
          </tbody>
        </table>
        {#if g.samlet}
          <p class="mt-1">
            Samlet justering {formatDate(g.samlet.dato)} for {g.samlet.antall_ar} år:
            {justeringTekst(g.samlet.justering_ore)}{g.samlet.voucher ? ", bilag " + g.samlet.voucher : ""}.
          </p>
        {:else if kanSkrive}
          <form class="flex flex-wrap gap-2 items-end mt-2" onsubmit={(e) => lagreBruk(g, e)}>
            <label class="fieldset py-0">
              <span class="fieldset-legend">År</span>
              <select class="select select-sm w-24" bind:value={() => bruk[g.id]?.ar ?? g.ar[0].ar, (v) => (bruk[g.id] = { ...bruk[g.id], ar: v })}>
                {#each g.ar as y (y.ar)}<option value={y.ar}>{y.ar}</option>{/each}
              </select>
            </label>
            <label class="fieldset py-0">
              <span class="fieldset-legend">Fradragsandel (%)</span>
              <input class="input input-sm w-24" inputmode="decimal" bind:value={() => bruk[g.id]?.fradrag ?? "", (v) => (bruk[g.id] = { ...bruk[g.id], fradrag: v })} />
            </label>
            <button class="btn btn-sm mb-1">Lagre bruk</button>
            <button type="button" class="btn btn-sm btn-ghost mb-1" onclick={() => (samlet = { g, hendelse: g.type === "fast_eiendom" ? "overdragelse" : "salg", dato: today(), vederlag: "" })}>
              Samlet justering …
            </button>
          </form>
          {#if samlet?.g.id === g.id}
            <form class="flex flex-wrap gap-2 items-end mt-2 p-3 rounded-box bg-base-200" onsubmit={seOverSamlet}>
              <label class="fieldset py-0">
                <span class="fieldset-legend">Hendelse</span>
                <select class="select select-sm" bind:value={samlet.hendelse} onchange={() => (samlet.forslag = null)}>
                  {#if g.type === "driftsmiddel"}<option value="salg">Salg med mva</option>{/if}
                  {#if g.type === "fast_eiendom"}<option value="overdragelse">Overdragelse</option>{/if}
                  <option value="opphor">Opphør av mva-pliktig virksomhet</option>
                </select>
              </label>
              <label class="fieldset py-0">
                <span class="fieldset-legend">Dato</span>
                <input type="date" class="input input-sm" required bind:value={samlet.dato} oninput={() => (samlet.forslag = null)} />
              </label>
              {#if samlet.hendelse === "salg"}
                <label class="fieldset py-0">
                  <span class="fieldset-legend">Vederlag uten mva (kr)</span>
                  <input class="input input-sm w-36" inputmode="decimal" bind:value={samlet.vederlag} oninput={() => (samlet.forslag = null)} />
                </label>
              {/if}
              <button class="btn btn-sm mb-1">Se over</button>
              <button type="button" class="btn btn-sm btn-ghost mb-1" onclick={() => (samlet = null)}>Avbryt</button>
              {#if samlet.forslag}
                <div class="basis-full">
                  <p>Samlet justering: <span class="font-medium">{justeringTekst(samlet.forslag.svar.justering_ore)}</span>. Den kan bare tilbakeføres med et motbilag.</p>
                  <button type="button" class="btn btn-sm btn-primary mt-1" onclick={bokforSamlet}>Bokfør samlet justering</button>
                </div>
              {/if}
            </form>
          {/if}
        {/if}
      </section>
    {:else}
      <p class="text-sm opacity-70 mt-2">Ingen kapitalvarer registrert.</p>
    {/each}

    {#if kanSkrive && goods.length}
      <div class="flex flex-wrap gap-2 items-end mt-4 border-t border-base-200 pt-3">
        <label class="fieldset py-0">
          <span class="fieldset-legend">Årsjustering for</span>
          <input type="number" class="input input-sm w-24" bind:value={ar} oninput={() => (arsforslag = null)} />
        </label>
        <button class="btn btn-sm mb-1" onclick={seOverAr}>Se over</button>
      </div>
      {#if arsforslag}
        <div class="text-sm mt-2">
          {#if arsforslag.svar.justeringer.length}
            <ul>
              {#each arsforslag.svar.justeringer as j (j.id)}
                <li>{j.navn}: {justeringTekst(j.justering_ore)}</li>
              {/each}
            </ul>
            <p class="opacity-70">Bokføres 31.12.{arsforslag.ar} og meldes i 6. termin.</p>
            <button class="btn btn-sm btn-primary mt-1" onclick={bokforAr}>Bokfør årsjustering</button>
          {:else}
            <p class="opacity-70">Ingenting å justere for {arsforslag.ar}.</p>
          {/if}
        </div>
      {/if}
    {/if}

    {#if kanSkrive && kandidater.length}
      <form class="flex flex-wrap gap-2 items-end mt-4 border-t border-base-200 pt-3" onsubmit={registrer}>
        <label class="fieldset py-0">
          <span class="fieldset-legend">Driftsmiddel</span>
          <select class="select select-sm" bind:value={ny.asset}>
            <option value="">Velg …</option>
            {#each kandidater as a (a.asset_id)}<option value={a.asset_id}>{a.navn}</option>{/each}
          </select>
        </label>
        <label class="fieldset py-0">
          <span class="fieldset-legend">Type</span>
          <select class="select select-sm" bind:value={ny.type}>
            <option value="driftsmiddel">Driftsmiddel (5 år)</option>
            <option value="fast_eiendom">Fast eiendom (10 år)</option>
          </select>
        </label>
        <label class="fieldset py-0">
          <span class="fieldset-legend">Inngående mva (kr)</span>
          <input class="input input-sm w-32" inputmode="decimal" bind:value={ny.mva} />
        </label>
        <label class="fieldset py-0">
          <span class="fieldset-legend">Fradragsandel (%)</span>
          <input class="input input-sm w-20" inputmode="decimal" bind:value={ny.fradrag} />
        </label>
        {#if ny.type === "fast_eiendom"}
          <label class="fieldset py-0">
            <span class="fieldset-legend">Fullført (ferdigattest)</span>
            <input type="date" class="input input-sm" bind:value={ny.start} />
          </label>
        {/if}
        <button class="btn btn-sm mb-1">Registrer kapitalvare</button>
      </form>
    {/if}
  {/if}
</Card>
