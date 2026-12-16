<script>
  // SAF-T Financial for the chosen year: the standard file the
  // bokføringspliktige hands over on request (bokføringsforskriften
  // § 7-8), generated from the ledger and validated against Skatteetaten's
  // schema. Moved here from Mva: it covers the whole ledger, not VAT.
  import { download } from "../../lib/download.js";
  import { api, post } from "../../lib/api.js";
  import { bekreft } from "../../lib/dialog.svelte.js";
  import { formatDate } from "../../lib/format.js";
  import { toast } from "../../lib/toast.svelte.js";
  import { harRett } from "../../lib/me.svelte.js";

  let { companyId, year } = $props();
  let merknad = $state(null);

  // Delivery to a control (#183): Skatteetaten's request names the
  // control's dialog in Altinn; the file goes there directly.
  let liste = $state(null);
  let dialogid = $state("");
  let epost = $state("");
  let sender = $state(false);
  let kanLevere = $derived(harRett(companyId, "SKATTEMELDING_SEND"));
  let iAr = $derived((liste?.innsendinger ?? []).filter((i) => i.regnskapsar === year));

  async function hent() {
    try {
      liste = await api("/companies/" + companyId + "/saft/submissions");
    } catch (error) {
      toast(error.message, false);
    }
  }
  $effect(() => {
    companyId;
    hent();
  });

  async function lever(event) {
    event.preventDefault();
    const ok = await bekreft(
      "SAF-T for " + year + " lages fra hovedboken nå og sendes til kontrollen i Skatteetaten. " +
        "Skatteetaten kontrollerer filen før den leveres.",
      { tittel: "Lever SAF-T til Skatteetaten", ok: "Lever" },
    );
    if (!ok) return;
    sender = true;
    try {
      await post("/companies/" + companyId + "/saft/submit?year=" + year, {
        dialogid: dialogid.trim(),
        ...(epost.trim() ? { epost: epost.trim() } : {}),
      });
      toast("SAF-T for " + year + " er levert til Skatteetaten", true);
      dialogid = "";
    } catch (error) {
      toast(error.message, false);
    } finally {
      sender = false;
      await hent();
    }
  }

  async function lastNed() {
    merknad = null;
    const svar = await download("/companies/" + companyId + "/reports/saft?year=" + year, "saf-t-" + year + ".xml");
    // Skatteetaten has not published this year's code list yet (#418):
    // the file uses the newest one and says so in its header.
    if (svar?.headers?.get("x-saft-code-list-fallback")) {
      merknad = {
        year,
        tekst:
          "Skatteetaten har ikke publisert grupperingskodene for " + year + " ennå, så filen bruker kodelisten " +
        svar.headers.get("x-saft-code-list") + ". Det står også i filen. Last ned på nytt når listen er på plass.",
      };
    }
  }
</script>

<p class="mb-3">
  Hele regnskapet for {year} i Skatteetatens standardformat. Filen lages fra hovedboken når du laster den ned, og
  kontrolleres mot Skatteetatens skjema.
</p>
<button class="btn btn-primary" onclick={lastNed}>
  Last ned SAF-T {year}
</button>
{#if merknad?.year === year}
  <div role="status" class="alert alert-info mt-3"><span>{merknad.tekst}</span></div>
{/if}

{#if kanLevere && liste?.innsending_mulig}
  <form class="mt-6 flex flex-col gap-3 max-w-xl" onsubmit={lever}>
    <h3 class="font-semibold">Lever til Skatteetaten ved kontroll</h3>
    <p class="text-sm">
      Har Skatteetaten bedt om regnskapet i en kontroll? Lim inn dialog-id-en fra henvendelsen i Altinn, så sendes
      filen dit.
    </p>
    <label class="form-control">
      <span class="label-text">Dialog-id fra Skatteetatens henvendelse</span>
      <input
        class="input input-bordered font-mono"
        required
        pattern={"[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}"}
        placeholder="3fa85f64-5717-4562-b3fc-2c963f66afa6"
        bind:value={dialogid}
      />
    </label>
    <label class="form-control">
      <span class="label-text">E-post saksbehandleren kan kontakte (valgfri, ellers din egen)</span>
      <input class="input input-bordered" type="email" bind:value={epost} />
    </label>
    <button class="btn btn-primary self-start" disabled={sender}>
      {sender ? "Leverer …" : "Lever SAF-T " + year}
    </button>
  </form>
{/if}
{#if iAr.length}
  <div class="overflow-x-auto mt-4">
    <table class="table table-sm">
      <thead><tr><th>Dato</th><th>Status</th><th>Forsendelse</th><th>SHA-256</th></tr></thead>
      <tbody>
        {#each iAr as i (i.id)}
          <tr>
            <td>{formatDate(i.opprettet)}</td>
            <td>{i.status === "levert" ? "Levert" : i.status === "feilet" ? "Ikke levert" : "Ukjent"}</td>
            <td class="font-mono text-xs">{i.forsendelse_id ?? i.feil ?? ""}</td>
            <td class="font-mono text-xs" title={i.sha256}>{i.sha256.slice(0, 12)}…</td>
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
{/if}
