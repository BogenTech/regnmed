<script>
  // Tjenestepensjon, OTP (docs/lonn.md, #46): the agreements the a-melding
  // names each month, and the premiums that were paid, which regnmed books
  // arbeidsgiveravgift on. The premium itself is booked from its invoice.
  import { onDestroy } from "svelte";
  import { api, post, refused, send } from "../../lib/api.js";
  import { toast } from "../../lib/toast.svelte.js";
  import { bekreft, skjema, sporsmal } from "../../lib/dialog.svelte.js";
  import { kr, formatDate, today } from "../../lib/format.js";
  import { strictOre } from "../../lib/planer.js";
  import { harRett } from "../../lib/me.svelte.js";
  import Card from "../../components/Card.svelte";

  let { companyId, ansatte, onDone } = $props();

  let data = $state(null);
  let busy = $state(false);
  let gone = false;
  onDestroy(() => (gone = true));

  let base = $derived("/companies/" + companyId + "/payroll/pension");
  let canEdit = $derived(harRett(companyId, "LONN_SKRIV"));
  let canBook = $derived(harRett(companyId, "LONN_KJOR"));

  async function load() {
    const id = companyId;
    let svar;
    try {
      svar = await api(base);
    } catch (error) {
      svar = { feil: error.message };
    }
    if (id === companyId) data = svar;
  }
  $effect(() => {
    companyId;
    ansatte; // stillingsprosent decides whether a scheme is required
    load();
  });

  async function run(action, done) {
    busy = true;
    try {
      toast(done(await action()), true);
    } catch (error) {
      toast(error.message, false);
    } finally {
      busy = false;
      await load();
    }
  }

  async function addAgreement() {
    // The user can switch company while the name is looked up.
    const id = companyId;
    const url = base + "/agreements";
    let v = { fra: today() };
    let melding = "Oppgi selskapet avtalen er med, ikke en agent eller megler.";
    // A refused number opens the form again with what was typed.
    while (true) {
      v = await skjema(
        "Registrer pensjonsavtale",
        [
          { navn: "nummer", etikett: "Pensjonsinnretningens organisasjonsnummer", standard: v.nummer },
          {
            navn: "navn",
            etikett: "Navn",
            valgfri: true,
            hjelp: "Hentes fra Enhetsregisteret når feltet er tomt.",
          },
          {
            navn: "utenlandsk",
            etikett: "Utenlandsk pensjonsinnretning (oppgi dens egen ID)",
            type: "checkbox",
            standard: v.utenlandsk,
          },
          { navn: "fra", etikett: "Avtalen gjelder fra", type: "date", standard: v.fra },
        ],
        { ok: "Registrer", melding },
      );
      if (!v) return;
      if (v.navn || v.utenlandsk) break;
      busy = true;
      try {
        const nummer = encodeURIComponent(v.nummer.replace(/\s/g, ""));
        v.navn = (await api("/registry/enheter/" + nummer + "?authorisations=false")).navn;
        break;
      } catch (error) {
        if (!refused(error) || gone || id !== companyId) {
          toast("Pensjonsavtalen ble ikke registrert: " + error.message, false);
          return;
        }
        melding = "Fikk ikke hentet navnet: " + error.message + ". Rett nummeret, eller skriv navnet selv.";
      } finally {
        busy = false;
      }
    }
    await run(
      () =>
        post(url, {
          leverandor_id: v.nummer,
          leverandor: v.navn,
          utenlandsk: v.utenlandsk,
          fra: v.fra,
        }),
      () => "Avtalen med " + v.navn + " er registrert og blir med i a-meldingen",
    );
  }

  async function endAgreement(a) {
    const til = await sporsmal("Siste dag avtalen med " + a.leverandor + " gjelder", {
      type: "date",
      standard: a.til ?? today(),
      valgfri: true,
      melding: "Avtalen er med i a-meldingen til og med måneden den slutter. Tom dato lar den løpe videre.",
      ok: "Lagre",
    });
    if (til === null) return;
    await run(
      () => send("PUT", base + "/agreements/" + a.id, { til: til || null }),
      () => (til ? "Avtalen slutter " + formatDate(til) : "Avtalen løper videre"),
    );
  }

  async function removeAgreement(a) {
    const ja = await bekreft(
      "Fjern avtalen bare hvis den ble registrert ved en feil. Er den avsluttet, setter du siste dag i stedet.",
      { tittel: "Fjerne avtalen med " + a.leverandor + "?", ok: "Fjern", farlig: true },
    );
    if (!ja) return;
    await run(
      () => api(base + "/agreements/" + a.id, { method: "DELETE" }),
      () => "Avtalen er fjernet",
    );
  }

  const avgiftText = (ore) =>
    ore ? "arbeidsgiveravgiften er endret med " + kr(ore) : "arbeidsgiveravgiften er uendret";

  async function addPremium() {
    const v = await skjema(
      "Registrer betalt pensjonspremie",
      [
        { navn: "betalt", etikett: "Betalt dato", type: "date", standard: today() },
        {
          navn: "belop",
          etikett: "Beløp i kroner, arbeidsgivers andel",
          hjelp: "Ta med administrasjonskostnader. Trekk fra det de ansatte har betalt selv, og det som er dekket av premiefondet.",
        },
        { navn: "notat", etikett: "Notat, for eksempel fakturanummer", valgfri: true },
      ],
      {
        ok: "Registrer",
        melding: "Fakturaen bokføres som vanlig. Her bokføres bare arbeidsgiveravgiften av den.",
      },
    );
    if (!v) return;
    const belop = strictOre(v.belop);
    if (belop == null) {
      toast("Skriv beløpet i kroner, f.eks. 4 000 eller 4 000,50", false);
      return;
    }
    await run(
      () => post(base + "/premiums", { betalt: v.betalt, belop_ore: belop, notat: v.notat || null }),
      (svar) => "Premien er registrert, og " + avgiftText(svar.arbeidsgiveravgift_ore),
    );
    onDone(); // the month may have to be reported again
  }

  async function cancelPremium(p) {
    const ja = await bekreft(
      "Arbeidsgiveravgiften av premien føres tilbake med et nytt bilag. Registreringen blir stående som annullert.",
      { tittel: "Annullere premien på " + kr(p.belop_ore) + "?", ok: "Annuller premien", farlig: true },
    );
    if (!ja) return;
    await run(
      () => post(base + "/premiums/" + p.id + "/cancel", {}),
      (svar) => "Premien er annullert, og " + avgiftText(svar.arbeidsgiveravgift_ore),
    );
    onDone();
  }

  let iDag = $derived(data?.avtaler?.some((a) => a.fra <= today() && (!a.til || a.til >= today())));
</script>

<Card title="Tjenestepensjon (OTP)">
  {#if !data}
    <span class="loading loading-spinner" aria-label="Laster tjenestepensjon"></span>
  {:else if data.feil}
    <p class="text-sm opacity-60">{data.feil}</p>
  {:else}
    {#if data.plikt.ser_ut_til && !iDag}
      <div role="alert" class="alert alert-warning alert-soft mb-3 text-sm">
        <div>
          <p class="font-semibold">Dere ser ut til å ha plikt til tjenestepensjon</p>
          <p>
            Stillingsprosentene i ansattregisteret oppfyller vilkårene i OTP-loven § 1. Avtalen skal være på plass
            innen seks måneder etter at vilkårene ble oppfylt. Har dere en avtale, registrerer du den her. Eiere som
            ikke står i aksjeeierboken, regnes som vanlige ansatte.
          </p>
        </div>
      </div>
    {/if}
    {#if data.plikt.uten_stillingsprosent.length && !iDag}
      <p class="text-sm opacity-60 mb-3">
        Ikke regnet med, fordi stillingsprosenten mangler: {data.plikt.uten_stillingsprosent.join(", ")}.
      </p>
    {/if}

    <div class="flex flex-wrap items-center justify-between gap-2 mb-1">
      <h3 class="font-semibold text-sm">Avtaler</h3>
      {#if canEdit}
        <button class="btn btn-sm" class:btn-primary={!data.avtaler.length} onclick={addAgreement} disabled={busy}>
          Registrer avtale
        </button>
      {/if}
    </div>
    {#if data.avtaler.length}
      <ul class="mb-4 text-sm">
        {#each data.avtaler as a (a.id)}
          <li class="flex flex-wrap items-center gap-2 py-1">
            <span class="grow">
              {a.leverandor} ({a.leverandor_id}), fra {formatDate(a.fra)}{a.til ? " til " + formatDate(a.til) : ""}
            </span>
            {#if canEdit}
              <button class="btn btn-xs" onclick={() => endAgreement(a)} disabled={busy}
                aria-label={"Sett siste dag for avtalen med " + a.leverandor}>Siste dag</button>
              <button class="btn btn-xs btn-ghost" onclick={() => removeAgreement(a)} disabled={busy}
                aria-label={"Fjern avtalen med " + a.leverandor}>Fjern</button>
            {/if}
          </li>
        {/each}
      </ul>
    {:else}
      <p class="text-sm opacity-60 mb-4">Ingen avtale registrert.</p>
    {/if}

    {#if data.avtaler.length || data.premier.length}
      <div class="flex flex-wrap items-center justify-between gap-2 mb-1">
        <h3 class="font-semibold text-sm">Betalte premier</h3>
        {#if canBook}
          <button class="btn btn-sm btn-primary" onclick={addPremium} disabled={busy}>Registrer premie</button>
        {/if}
      </div>
      <p class="text-sm opacity-60 mb-2">
        Det skal betales arbeidsgiveravgift av premien i måneden den betales.
      </p>
      {#if data.premier.length}
        <div class="overflow-x-auto">
          <table class="table table-sm">
            <thead>
              <tr><th>Betalt</th><th class="text-right">Beløp</th><th>Notat</th><th>Registrert av</th><th></th></tr>
            </thead>
            <tbody>
              {#each data.premier as p (p.id)}
                <tr class:opacity-60={p.annullert}>
                  <td>{formatDate(p.betalt)}</td>
                  <td class="whitespace-nowrap text-right" class:line-through={p.annullert}>{kr(p.belop_ore)}</td>
                  <td>{p.notat ?? ""}</td>
                  <td>{p.registrert_av}</td>
                  <td class="text-right">
                    {#if p.annullert}
                      Annullert
                    {:else if canBook}
                      <button class="btn btn-xs btn-ghost" onclick={() => cancelPremium(p)} disabled={busy}
                        aria-label={"Annuller premien betalt " + formatDate(p.betalt)}>Annuller</button>
                    {/if}
                  </td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {/if}
    {/if}
  {/if}
</Card>
