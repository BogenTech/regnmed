<script>
  // The firm pays for its clients' subscriptions (#423, docs/abonnement.md §7).
  // One invoice a month to the firm, a line per client. Paying gives the
  // firm no rights in the client's company; access still comes from the
  // engagement. Members see the list, admins make the changes.
  import { api, post, send } from "../../lib/api.js";
  import { formatDate, kr } from "../../lib/format.js";
  import { toast } from "../../lib/toast.svelte.js";
  import { bekreft, skjema } from "../../lib/dialog.svelte.js";
  import Card from "../../components/Card.svelte";

  let { firmId } = $props();

  let data = $state(null);
  let loadFailed = $state(false);
  let working = $state(false);
  let epost = $state("");
  let adresse = $state("");

  const base = (id) => "/firms/" + id + "/billing";
  const STATUS = { prove: "Prøvetid", aktiv: "Aktiv", frist: "Betalingsfrist", sperret: "Sperret" };

  function show(answer) {
    data = answer;
    epost = answer.epost || "";
    adresse = answer.adresse || "";
  }

  function load() {
    const id = firmId;
    loadFailed = false;
    api(base(id))
      .then((answer) => id === firmId && show(answer))
      .catch(() => id === firmId && (loadFailed = true));
  }

  $effect(() => {
    void firmId;
    data = null;
    load();
  });

  let kontaktKlar = $derived(!!(data?.epost && data?.adresse));
  let vi = $derived((data?.klienter || []).filter((k) => k.betaler?.vi && !k.betaler.til));

  async function act(fn) {
    working = true;
    try {
      await fn();
      load();
    } catch (error) {
      toast(error.message, false);
    } finally {
      working = false;
    }
  }

  const saveContact = () =>
    act(async () => {
      await send("PUT", base(firmId), { epost, adresse });
      toast("Fakturaadressen er lagret", true);
    });

  function planName(slug) {
    return data.planer.find((p) => p.plan === slug)?.navn || slug;
  }

  async function takeOver(k) {
    let body = {};
    if (!k.plan) {
      const svar = await skjema(
        "Velg pakke for " + k.navn,
        [
          {
            navn: "plan",
            etikett: "Pakke",
            type: "select",
            valg: data.planer.map((p) => [p.plan, p.navn + " – " + kr(p.pris_ore_per_mnd) + " kr/mnd"]),
            standard: data.planer.find((p) => p.fremhevet)?.plan || data.planer[0]?.plan,
          },
        ],
        {
          melding: "Klienten har ikke abonnement ennå. Byrået betaler fra i dag, og blir fakturert fra neste månedsskifte.",
          ok: "Betal for klienten",
        },
      );
      if (!svar) return;
      body = { plan: svar.plan };
    } else if (
      !(await bekreft(
        "Byrået betaler for " + k.navn + " (" + planName(k.plan) + ") fra neste faktura. Klienten ser at byrået betaler, og får ingen faktura selv.",
        { tittel: "Betal for klienten", ok: "Betal for klienten" },
      ))
    ) {
      return;
    }
    act(async () => {
      await post(base(firmId) + "/clients/" + k.company_id, body);
      toast("Byrået betaler nå for " + k.navn, true);
    });
  }

  async function letGo(k) {
    if (
      !(await bekreft(
        "Byrået betaler ut denne måneden. Deretter må " + k.navn + " tegne abonnement selv; klienten får 14 dagers frist og mister aldri tilgang til å lese eller eksportere.",
        { tittel: "Slutt å betale for klienten", ok: "Slutt å betale", farlig: true },
      ))
    ) {
      return;
    }
    act(async () => {
      const answer = await post(base(firmId) + "/clients/" + k.company_id + "/end", {});
      toast("Byrået betaler til " + formatDate(answer.til), true);
    });
  }

  function payerText(k) {
    if (!k.betaler) return k.status === "prove" ? "Ingen (prøvetid)" : "Klienten selv";
    const til = k.betaler.til ? " til " + formatDate(k.betaler.til) : "";
    return (k.betaler.vi ? "Byrået" : k.betaler.byra) + til;
  }
</script>

{#if loadFailed}
  <Card title="Abonnement for klientene">
    <p>Kunne ikke hente abonnementene. Last siden på nytt.</p>
  </Card>
{:else if data}
  <Card title="Abonnement for klientene">
    <p class="mb-3">
      Byrået kan betale regnmed-abonnementet for klientene sine og få én samlet faktura i måneden, med
      én linje per klient. Hva byrået fakturerer klienten, avgjør byrået selv. Å betale gir ingen
      ekstra tilgang; den følger fortsatt oppdraget.
    </p>
    {#if data.admin}
      <form
        class="grid gap-3 sm:grid-cols-2 max-w-2xl"
        onsubmit={(e) => {
          e.preventDefault();
          saveContact();
        }}
      >
        <label class="form-control">
          <span class="label-text mb-1">E-post for fakturaen</span>
          <input class="input input-bordered" type="email" bind:value={epost} required autocomplete="email" />
        </label>
        <label class="form-control">
          <span class="label-text mb-1">Fakturaadresse</span>
          <input class="input input-bordered" bind:value={adresse} required placeholder="Gate 1, 0150 Oslo" autocomplete="street-address" />
        </label>
        <button class="btn sm:col-span-2 justify-self-start" disabled={working} aria-busy={working}>
          Lagre fakturaadresse
        </button>
      </form>
      {#if !kontaktKlar}
        <p class="mt-2 text-sm font-medium" role="status">
          Fyll ut e-post og fakturaadresse før byrået kan betale for klienter.
        </p>
      {/if}
    {:else if !kontaktKlar}
      <p class="text-sm opacity-70">En administrator i byrået setter opp fakturaadressen.</p>
    {/if}

    {#if data.klienter.length}
      <div class="overflow-x-auto mt-4">
        <table class="table table-sm">
          <thead>
            <tr>
              <th>Klient</th>
              <th>Pakke</th>
              <th>Status</th>
              <th>Betales av</th>
              {#if data.admin}<th><span class="sr-only">Handling</span></th>{/if}
            </tr>
          </thead>
          <tbody>
            {#each data.klienter as k (k.company_id)}
              <tr>
                <td>
                  <div>{k.navn}</div>
                  <div class="text-xs opacity-70 tabular-nums">{k.orgnr}</div>
                </td>
                <td>{k.plan ? planName(k.plan) : "–"}</td>
                <td>{STATUS[k.status] || k.status}</td>
                <td>{payerText(k)}</td>
                {#if data.admin}
                  <td class="text-right">
                    {#if k.betaler?.vi && !k.betaler.til}
                      <button class="btn btn-sm" onclick={() => letGo(k)} disabled={working}>Slutt å betale</button>
                    {:else if k.kort}
                      <span class="text-xs opacity-70">Betaler med kort</span>
                    {:else if !k.betaler || k.betaler.til}
                      <button
                        class="btn btn-sm btn-primary"
                        onclick={() => takeOver(k)}
                        disabled={working || !kontaktKlar || !!k.betaler}
                        title={k.betaler ? "Kan tas over fra " + formatDate(k.betaler.til) : ""}
                      >
                        Betal for klienten
                      </button>
                    {/if}
                  </td>
                {/if}
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
      {#if vi.length}
        <p class="mt-2 text-sm opacity-70">
          Byrået betaler for {vi.length === 1 ? "én klient" : vi.length + " klienter"}.
        </p>
      {/if}
    {:else}
      <p class="mt-3 text-sm opacity-70">Byrået har ingen klienter med aktivt oppdrag ennå.</p>
    {/if}
  </Card>
{/if}
