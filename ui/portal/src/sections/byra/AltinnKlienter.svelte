<script>
  // The firm's client system user in Altinn (docs/gov.md, «Klient-systembruker»).
  // The firm approves regnmed once, delegates its clients in Altinn, and
  // regnmed files for a client only while the engagement here AND the
  // delegation there both hold. Admin-only, like the rest of the firm's setup.
  import { api, post } from "../../lib/api.js";
  import { safeLink } from "../../lib/ehf.js";
  import { formatTime } from "../../lib/format.js";
  import { toast } from "../../lib/toast.svelte.js";
  import Card from "../../components/Card.svelte";

  let { firmId } = $props();

  const PAKKER = {
    "regnskapsforer-med-signeringsrettighet": "Regnskapsfører med signeringsrettighet (ikke trekkpålegg)",
    "regnskapsforer-uten-signeringsrettighet": "Regnskapsfører uten signeringsrettighet (ikke trekkpålegg)",
    "regnskapsforer-lonn": "Regnskapsfører lønn (a-melding, skattekort og trekkpålegg)",
  };

  let state_ = $state(null);
  let working = $state(false);
  let loadFailed = $state(false);
  let pakke = $state("regnskapsforer-med-signeringsrettighet");
  let link = $derived(safeLink(state_?.godkjenningslenke));
  let mangler = $derived((state_?.klienter || []).filter((k) => k.oppdrag && !k.delegert).length);

  // Not reactive: a click makes any check still in flight out of date.
  let clicks = 0;
  const url = (id) => "/firms/" + id + "/altinn/client-system-user";

  $effect(() => {
    const id = firmId;
    const clicksAtLoad = clicks;
    state_ = null;
    loadFailed = false;
    api(url(id))
      .then((answer) => {
        if (id !== firmId) return;
        state_ = answer;
        // Back from Altinn, or clients changed there since last time.
        if (["New", "Accepted", "Revoked"].includes(answer.status)) {
          return post(url(id) + "/check", {}).then((fresh) => {
            if (id === firmId && clicks === clicksAtLoad) state_ = fresh;
          }).catch(() => {});
        }
      })
      .catch(() => {
        if (id === firmId) loadFailed = true;
      });
  });

  async function send(path, body) {
    const id = firmId;
    clicks += 1;
    working = true;
    try {
      const answer = await post(path, body);
      if (id !== firmId) return;
      state_ = answer;
    } catch (error) {
      toast(error.message, false);
    } finally {
      working = false;
    }
  }

  const requestAccess = () => send(url(firmId), { pakke });
  const check = () => send(url(firmId) + "/check", {});
</script>

{#if loadFailed}
  <Card title="Altinn for klientene">
    <p>Kunne ikke hente status for Altinn-tilgangen. Last siden på nytt.</p>
  </Card>
{:else if state_?.tilgjengelig}
  <Card title="Altinn for klientene">
    {#if state_.godkjent}
      <p>
        regnmed er godkjent i Altinn for byrået{state_.tilgangspakke
          ? " (" + (PAKKER[state_.tilgangspakke] || state_.tilgangspakke) + ")"
          : ""}. Byrået leverer for en klient når den både har oppdrag her og er delegert til
        regnmed i Altinn.
      </p>
      {#if state_.klientliste_feilet}
        <p class="mt-2 text-sm font-medium" role="status">
          Altinn ga ikke listen over klientene. Til den kan leses, leverer ikke regnmed for noen
          klient i byråets navn. Er systembrukeren slettet i Altinn, må byrået koble til på nytt.
        </p>
      {/if}
      {#if mangler}
        <p class="mt-2 text-sm font-medium" role="status">
          {mangler === 1
            ? "Én klient med oppdrag er ikke delegert ennå. Legg den"
            : mangler + " klienter med oppdrag er ikke delegert ennå. Legg dem"} til under
          «Systemtilganger» i Altinn, og sjekk på nytt.
        </p>
      {/if}
      {#if state_.klienter.length}
        <div class="overflow-x-auto mt-3">
          <table class="table table-sm">
            <thead>
              <tr><th>Klient</th><th>Orgnr</th><th>Oppdrag i regnmed</th><th>Delegert i Altinn</th></tr>
            </thead>
            <tbody>
              {#each state_.klienter as k (k.orgnr)}
                <tr>
                  <td>{k.navn || "–"}</td>
                  <td class="tabular-nums">{k.orgnr}</td>
                  <td>{k.oppdrag ? "Ja" : "Nei"}</td>
                  <td>{k.delegert ? "Ja" : "Nei"}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {/if}
      <p class="mt-2 text-xs opacity-70">
        {state_.klienter_sjekket
          ? "Sist sjekket i Altinn " + formatTime(state_.klienter_sjekket) + "."
          : "Ikke sjekket i Altinn ennå."}
      </p>
      <button class="btn mt-3 self-start" onclick={check} disabled={working} aria-busy={working}>
        Sjekk i Altinn
      </button>
    {:else}
      <p class="mb-3">
        Koble byrået til Altinn én gang, så kan regnmed levere a-melding, aksjonærregisteroppgave og
        hente skattekort for klientene uten at hver klient må godkjenne regnmed selv. Daglig leder
        eller en med tilgangsstyring i byrået godkjenner i Altinn.
      </p>
      {#if state_.status === "Revoked"}
        <p class="mb-3 text-sm font-medium" role="status">
          Tilgangen er slettet i Altinn. regnmed leverer ikke for klientene i byråets navn før den er
          godkjent på nytt.
        </p>
      {:else if state_.status && state_.status !== "New"}
        <p class="mb-3 text-sm opacity-70">Forrige forespørsel ble ikke godkjent. Du kan sende en ny.</p>
      {/if}
      {#if link}
        <a class="btn btn-primary" href={link}>Godkjenn i Altinn</a>
        <button class="btn ml-2" onclick={check} disabled={working} aria-busy={working}>
          Sjekk status
        </button>
      {:else}
        <label class="form-control max-w-md">
          <span class="label-text mb-1">Tilgangspakke</span>
          <select class="select select-bordered" bind:value={pakke}>
            {#each state_.tilgangspakker as p (p)}
              <option value={p}>{PAKKER[p] || p}</option>
            {/each}
          </select>
        </label>
        <p class="mt-1 text-xs opacity-70">
          Bare én pakke: Altinn krever at klienten har gitt byrået alle pakkene som er valgt.
        </p>
        <button class="btn btn-primary mt-3 self-start" onclick={requestAccess} disabled={working} aria-busy={working}>
          Koble til Altinn
        </button>
      {/if}
    {/if}
  </Card>
{/if}
