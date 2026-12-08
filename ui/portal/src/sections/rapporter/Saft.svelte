<script>
  // SAF-T Financial for the chosen year: the standard file the
  // bokføringspliktige hands over on request (bokføringsforskriften
  // § 7-8), generated from the ledger and validated against Skatteetaten's
  // schema. Moved here from Mva: it covers the whole ledger, not VAT.
  import { download } from "../../lib/download.js";

  let { companyId, year } = $props();
  let merknad = $state(null);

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
