<script>
  // The company as an EHF sender (docs/efaktura.md §3.6). A worker registers
  // it, but someone who can sign for the company must confirm their identity
  // at the access point. Once verified it can also choose to RECEIVE EHF
  // into the bilagsinnboks (§3.8) -- an explicit, logged, reversible choice.
  import { api, post } from "../../lib/api.js";
  import { bekreft } from "../../lib/dialog.svelte.js";
  import { formatDate } from "../../lib/format.js";
  import { safeLink } from "../../lib/ehf.js";
  import { waitForJob } from "../../lib/jobs.js";
  import { harRett } from "../../lib/me.svelte.js";
  import { toast } from "../../lib/toast.svelte.js";
  import Card from "../../components/Card.svelte";

  let { companyId } = $props();

  let status = $state(null);
  let receiver = $state(null);
  let link = $state(null);
  let working = $state(false);
  let notYet = $state(false);

  $effect(() => {
    const id = companyId;
    status = null;
    receiver = null;
    link = null;
    notYet = false;
    if (!harRett(id, "SELSKAP_ADMIN")) return;
    api("/companies/" + id + "/peppol/sender")
      .then((answer) => {
        if (id === companyId) status = answer;
      })
      .catch(() => {});
    api("/companies/" + id + "/peppol/receiver")
      .then((answer) => {
        if (id === companyId) receiver = answer;
      })
      .catch(() => {});
  });

  async function setReceiving(mottar) {
    const ok = await bekreft(
      mottar
        ? "Selskapet publiseres i ELMA som mottaker av EHF. Fra da av må leverandørene sende fakturaene sine hit som EHF, og de havner i bilagsinnboksen. Er selskapet registrert som mottaker i et annet system, må det avregistreres der først."
        : "Selskapet tas ut av ELMA. Leverandørene sender da fakturaene sine på annen måte. Dokumenter som alt er mottatt, blir liggende.",
      {
        tittel: mottar ? "Ta imot EHF?" : "Slutte å ta imot EHF?",
        ok: mottar ? "Ta imot EHF" : "Slutt å ta imot",
        farlig: !mottar,
      },
    );
    if (!ok) return;
    working = true;
    try {
      const path = "/companies/" + companyId + "/peppol/receiver";
      const started = await post(path, { mottar });
      await waitForJob(companyId, started.job_id);
      receiver = await api(path);
      toast(mottar ? "Selskapet tar imot EHF" : "Selskapet tar ikke lenger imot EHF", true);
    } catch (error) {
      toast(error.message, false);
      receiver = await api("/companies/" + companyId + "/peppol/receiver").catch(() => receiver);
    } finally {
      working = false;
    }
  }

  async function activate() {
    const checking = !!link;
    working = true;
    try {
      const path = "/companies/" + companyId + "/peppol/sender";
      const started = await post(path, {});
      const result = await waitForJob(companyId, started.job_id);
      link = safeLink(result.verifiseringslenke);
      status = await api(path);
      notYet = checking && !result.er_verifisert;
      if (result.er_verifisert) toast("Selskapet kan sende EHF", true);
    } catch (error) {
      toast(error.message, false);
    } finally {
      working = false;
    }
  }
</script>

{#if status?.tilgjengelig}
  <Card title="EHF-faktura">
    {#if status.er_verifisert}
      <p class="mb-3">Selskapet er verifisert og kan sende EHF.</p>
      {#if receiver}
        <h3 class="font-semibold mt-2">Motta EHF</h3>
        {#if receiver.onsket !== null && receiver.onsket !== receiver.registrert}
          <p class="mb-3 text-warning" role="status">
            Endringen er ikke bekreftet av tilgangspunktet ennå. Prøv igjen om litt.
          </p>
        {/if}
        {#if receiver.registrert}
          <p class="mb-3">
            Selskapet tar imot EHF. Fakturaer fra leverandørene havner i bilagsinnboksen,
            merket «Peppol», med forslag til bokføring.
          </p>
          <button class="btn self-start" onclick={() => setReceiving(false)} disabled={working}>
            Slutt å ta imot EHF
          </button>
        {:else}
          <p class="mb-3">
            Plikten til å motta EHF gjelder fra 2030, men selskapet kan velge det nå. Da kommer
            leverandørfakturaene rett inn i bilagsinnboksen.
          </p>
          <button class="btn self-start" onclick={() => setReceiving(true)} disabled={working}>
            Ta imot EHF
          </button>
        {/if}
        {#if receiver.endringer?.length}
          <details class="mt-3">
            <summary class="cursor-pointer text-sm opacity-70">Endringer</summary>
            <ul class="text-sm mt-1">
              {#each receiver.endringer as e (e.tidspunkt)}
                <li>{formatDate(e.tidspunkt)}: {e.mottar ? "slått på" : "slått av"} av {e.av}</li>
              {/each}
            </ul>
          </details>
        {/if}
      {/if}
    {:else}
      <p class="mb-3">
        Fra 1. januar 2027 må fakturaer til kjøpere som tar imot EHF, sendes som EHF. En som
        kan signere for selskapet må bekrefte identiteten sin én gang.
      </p>
      {#if link}
        <p class="mb-3" role="status">
          {#if notYet}
            Identiteten er ikke bekreftet ennå. Er du ferdig på den andre siden, kan det ta litt
            tid. Trykk «Sjekk status» igjen om litt.
          {:else}
            Selskapet er meldt inn. Nå må du bekrefte identiteten din på en egen side, som åpnes i
            en ny fane. Kom tilbake hit når du er ferdig, og trykk «Sjekk status».
          {/if}
        </p>
        <div class="flex flex-wrap gap-2">
          <a class="btn btn-primary" href={link} target="_blank" rel="noopener noreferrer">
            Bekreft identiteten (ny fane)
          </a>
          <button class="btn" onclick={activate} disabled={working}>Sjekk status</button>
        </div>
      {:else}
        <button class="btn btn-primary self-start" onclick={activate} disabled={working}>
          {status.aktivert ? "Fortsett verifiseringen" : "Aktiver EHF"}
        </button>
      {/if}
    {/if}
  </Card>
{/if}
