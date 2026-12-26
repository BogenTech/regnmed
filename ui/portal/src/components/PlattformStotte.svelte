<script>
  // Opening and using support access to one company (docs/auth.md §8).
  // The server decides; this card asks for what it requires.
  import { api, post } from "../lib/api.js";
  import { toast } from "../lib/toast.svelte.js";
  import { bekreft, skjema } from "../lib/dialog.svelte.js";
  import { formatTime } from "../lib/format.js";
  import { loadMe } from "../lib/me.svelte.js";
  import Card from "./Card.svelte";
  import SupportAccessList from "./SupportAccessList.svelte";

  let { companyId, navn } = $props();

  let data = $state(null);
  let feil = $state(null);
  let min = $derived(data?.entries.find((e) => e.id === data.mine));
  let base = $derived("/platform/companies/" + companyId + "/support-access");

  async function last() {
    try {
      data = await api(base);
      feil = null;
    } catch (error) {
      feil = error.message;
    }
  }
  $effect(() => {
    void companyId;
    last();
  });

  async function gjor(sti, kropp, melding) {
    try {
      await post(base + sti, kropp);
      toast(melding, true);
      // The menu and the banner follow what /me says is open.
      await Promise.all([last(), loadMe(true)]);
    } catch (error) {
      toast(error.message, false);
    }
  }

  async function aapne() {
    const svar = await skjema(
      "Åpne støttetilgang til " + navn + "?",
      [{ navn: "reason", etikett: "Hvorfor trenger du den?", type: "textarea", hjelp: "Kunden leser dette." }],
      {
        ok: "Åpne tilgang",
        melding: "Du kan lese regnskapet, uten lønn, i 24 timer. Kunden får e-post med en gang.",
      },
    );
    if (svar) await gjor("", { reason: svar.reason }, "Tilgangen er åpen i 24 timer");
  }

  function naa() {
    const n = new Date();
    return new Date(n.getTime() - n.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
  }

  async function utvid(kind) {
    const lonn = kind === "payroll";
    const svar = await skjema(
      lonn ? "Slå på lønn?" : "Slå på endringer?",
      [
        { navn: "contact", etikett: "Hvem hos kunden ba om det?", hjelp: "Navn og hvordan, for eksempel «Kari Nordmann, telefon»." },
        { navn: "at", etikett: "Når ba de om det?", type: "datetime-local", standard: naa() },
      ],
      {
        ok: lonn ? "Slå på lønn" : "Slå på endringer",
        melding: "Kunden får e-post om det, og ser hvem du oppgir.",
      },
    );
    if (!svar) return;
    await gjor(
      "/" + min.id + "/extend",
      { kind, customer_contact: svar.contact, customer_asked_at: new Date(svar.at).toISOString() },
      lonn ? "Du kan se lønn" : "Du kan gjøre endringer",
    );
  }

  async function avslutt(e) {
    if (await bekreft("Tilgangen slutter med en gang.", { tittel: "Avslutt støttetilgangen?", ok: "Avslutt" }))
      await gjor("/" + e.id + "/end", {}, "Støttetilgangen er avsluttet");
  }

  let har = $derived((kind) => min?.events.some((h) => h.kind === kind));
</script>

<Card title="Støttetilgang">
  {#if feil}
    <p class="text-sm text-error" role="alert">{feil}</p>
    <button class="btn btn-sm self-start mt-2" onclick={last}>Prøv igjen</button>
  {:else if !data}
    <span class="loading loading-spinner" aria-label="Laster støttetilgang"></span>
  {:else}
    {#if min}
      <p class="text-sm mb-2">Du har tilgang til {formatTime(min.expires_at)}.</p>
      <div class="flex flex-wrap gap-2 mb-2">
        <a class="btn btn-sm btn-primary" href={"#/c/" + companyId + "/oversikt"}>Gå til regnskapet</a>
        {#if !har("changes")}
          <button class="btn btn-sm" onclick={() => utvid("changes")}>Slå på endringer</button>
        {/if}
        {#if !har("payroll")}
          <button class="btn btn-sm" onclick={() => utvid("payroll")}>Slå på lønn</button>
        {/if}
      </div>
      <p class="text-xs opacity-70 mb-2">
        Du kan ikke godkjenne betalinger, sende inn til myndighetene, se sykefravær eller styre hvem
        som har tilgang. Det må kunden gjøre selv.
      </p>
    {:else if data.allowed}
      <button class="btn btn-sm btn-primary self-start mb-2" onclick={aapne}>Åpne støttetilgang</button>
    {:else}
      <p class="text-sm">
        Selskapet har ikke godtatt kundevilkårene som åpner for støttetilgang. Be en administrator
        hos kunden godta dem, eller invitere deg.
      </p>
    {/if}
    {#if data.entries.length}
      <SupportAccessList entries={data.entries} onEnd={avslutt} />
    {/if}
  {/if}
</Card>
