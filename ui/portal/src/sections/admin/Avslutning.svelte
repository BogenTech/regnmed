<script>
  // Leaving regnmed (#72, docs/personvern.md §4–5): everything the company
  // has in one file, and closing it. Both work when the subscription is
  // blocked; the server decides who may.
  import { api, clearCache, post } from "../../lib/api.js";
  import { formatDate, formatTime, today } from "../../lib/format.js";
  import { company, harRett, loadMe } from "../../lib/me.svelte.js";
  import { toast } from "../../lib/toast.svelte.js";
  import { skjema } from "../../lib/dialog.svelte.js";
  import { download } from "../../lib/download.js";
  import Card from "../../components/Card.svelte";
  import LoadError from "../../components/LoadError.svelte";

  let { companyId } = $props();

  let closure = $state(null); // null = loading, { error } = failed
  let exports = $state([]);
  let busy = $state(null); // "export" | "closure"

  let erAdmin = $derived(harRett(companyId, "SELSKAP_ADMIN"));

  // Where each thing that must be stopped first is stopped.
  const STOPPES = {
    subscription: ["abonnement", "Til abonnementet"],
    ehf_receiver: ["firma", "Til EHF-innstillingene"],
  };

  async function hent() {
    const id = companyId;
    try {
      const [svar, log] = await Promise.all([
        api("/companies/" + id + "/closure"),
        harRett(id, "SELSKAP_ADMIN") ? api("/companies/" + id + "/exports") : { exports: [] },
      ]);
      if (id !== companyId) return;
      closure = svar;
      exports = log.exports;
    } catch (error) {
      if (id === companyId) closure = { error: error.message };
    }
  }

  $effect(() => {
    void companyId;
    closure = null;
    exports = [];
    hent();
  });

  // shortcut: the browser holds the file until it is complete, so a company
  // with many gigabytes of documents depends on its disk. Stream to disk
  // (showSaveFilePicker) if that ever fails for somebody.
  async function taUt() {
    const id = companyId;
    busy = "export";
    const filename = `regnmed_${company(id)?.orgnr ?? ""}_${today()}.zip`;
    const svar = await download("/companies/" + id + "/export", filename);
    busy = null;
    clearCache();
    if (id === companyId) await hent();
    // Another company may be open by now, with a log of its own.
    const mangler = id === companyId && exports[0]?.missing?.length;
    if (svar && mangler) {
      toast(`${mangler} filer kunne ikke leses. De står i MANGLER.csv.`, false);
    } else if (svar) {
      toast("Filen er lastet ned", true);
    }
  }

  async function sett(closed) {
    const svar = await skjema(
      closed ? "Avslutt selskapet?" : "Åpne selskapet igjen?",
      [{ navn: "note", etikett: "Begrunnelse", hjelp: "Lagres i historikken." }],
      closed
        ? {
            ok: "Avslutt selskapet",
            farlig: true,
            melding:
              "Ingenting nytt kan bokføres. E-postadressen for bilag slutter å virke, bankkoblinger kobles fra, og månedsfaktureringen stopper ved månedsskiftet. Alle data slettes 90 dager etter at den betalte perioden er slutt. Fram til da kan en administrator åpne selskapet igjen.",
          }
        : {
            ok: "Åpne igjen",
            melding:
              "E-postadressen for bilag, bankkoblinger og abonnement kommer ikke tilbake av seg selv.",
          },
    );
    if (!svar) return;
    busy = "closure";
    try {
      await post("/companies/" + companyId + "/closure", { closed, note: svar.note });
      await Promise.all([loadMe(true), hent()]);
      toast(closed ? "Selskapet er avsluttet" : "Selskapet er åpnet igjen", true);
    } catch (error) {
      toast(error.message, false);
    } finally {
      busy = null;
    }
  }
</script>

{#if !closure}
  <span class="loading loading-spinner loading-md" aria-label="Laster"></span>
{:else if closure.error}
  <LoadError error={closure.error} retry={hent} />
{:else}
  <Card title="Ta ut alle data">
    <p class="text-sm">
      Én zip-fil med alt selskapet har i regnmed: regnskapet som SAF-T, alle bilag og dokumenter, og
      resten som regneark. Det virker også når abonnementet er sperret eller selskapet er avsluttet.
    </p>
    {#if erAdmin}
      <p class="text-sm">
        Filen inneholder lønn og fødselsnummer. Lagre den et trygt sted.
      </p>
      <div>
        <button class="btn btn-sm btn-primary" disabled={!!busy} onclick={taUt}>
          {#if busy === "export"}<span class="loading loading-spinner loading-xs"></span>{/if}
          {busy === "export" ? "Lager filen …" : "Last ned alt"}
        </button>
      </div>
      {#if exports.length}
        <h3 class="font-semibold text-sm mt-3">Tatt ut tidligere</h3>
        <ul class="divide-y divide-base-200 text-sm">
          {#each exports as e (e.id)}
            <li class="py-1.5 flex flex-wrap gap-x-3">
              <span class="tabular-nums">{formatTime(e.created_at)}</span>
              <span>{e.created_by}</span>
              <span class="ml-auto opacity-70">
                {#if !e.finished_at}
                  ikke fullført
                {:else if e.missing.length}
                  {e.files} filer, {e.missing.length} kunne ikke leses
                {:else}
                  {e.files} filer
                {/if}
              </span>
            </li>
          {/each}
        </ul>
      {/if}
    {:else}
      <p class="text-sm opacity-70">Bare en administrator kan ta ut alle data.</p>
    {/if}
  </Card>

  <Card title={closure.closed ? "Selskapet er avsluttet" : "Avslutt selskapet"}>
    {#if closure.closed}
      <p class="text-sm">
        Ingenting nytt kan bokføres. Lesing og eksport virker fram til dataene slettes.
      </p>
      <p class="text-sm font-medium">
        {closure.deletion?.deletes_on
          ? "Alle data slettes " + formatDate(closure.deletion.deletes_on) + "."
          : "Alle data slettes 90 dager etter at den betalte perioden er slutt."}
      </p>
      <p class="text-sm">
        Selskapet må selv oppbevare regnskapet, normalt i fem år etter regnskapsårets slutt. Last
        ned alt før datoen.
      </p>
      {#if erAdmin}
        <div>
          <button class="btn btn-sm btn-outline" disabled={!!busy} onclick={() => sett(false)}>
            Åpne igjen
          </button>
        </div>
      {/if}
    {:else}
      <p class="text-sm">
        Når selskapet er avsluttet, kan ingenting nytt bokføres. Alt som er ført, kan fortsatt leses
        og tas ut i 90 dager etter at den betalte perioden er slutt. Deretter slettes alle data. Du
        får e-post minst 30 dager før.
      </p>
      {#if closure.blockers.length}
        <p class="text-sm font-medium">Dette må stoppes først:</p>
        <ul class="list-disc ml-5 text-sm space-y-1">
          {#each closure.blockers as b (b.slug)}
            <li>
              {b.description}
              {#if STOPPES[b.slug]}
                <a class="link" href={"#/c/" + companyId + "/admin/" + STOPPES[b.slug][0]}>
                  {STOPPES[b.slug][1]}
                </a>
              {/if}
            </li>
          {/each}
        </ul>
      {:else if erAdmin}
        <p class="text-sm">Ta ut alle data først, så du har din egen kopi.</p>
        <div>
          <button class="btn btn-sm btn-outline btn-error" disabled={!!busy} onclick={() => sett(true)}>
            Avslutt selskapet
          </button>
        </div>
      {:else}
        <p class="text-sm opacity-70">Bare en administrator kan avslutte selskapet.</p>
      {/if}
    {/if}
    {#if closure.history.length}
      <h3 class="font-semibold text-sm mt-3">Historikk</h3>
      <ul class="divide-y divide-base-200 text-sm">
        {#each closure.history as h (h.created_at)}
          <li class="py-1.5">
            {h.closed ? "Avsluttet" : "Åpnet igjen"}
            {formatTime(h.created_at)} av {h.created_by}: {h.note}
          </li>
        {/each}
      </ul>
    {/if}
  </Card>
{/if}
