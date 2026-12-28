<script>
  // Sammenstillingen til de ansatte (skatteforvaltningsforskriften § 7-13-2,
  // docs/lonn.md): innen 31. januar skal hver inntektsmottaker ha en
  // oversikt over det a-meldingene rapporterte om dem året før. Tallene er
  // de Skatteetaten tok imot, ikke regnet på nytt. Fødselsnummeret står
  // verken i listen eller i PDF-en: fødselsdato og ansattnummer, som på
  // lønnsslippen.
  import { api, post } from "../../lib/api.js";
  import { bekreft } from "../../lib/dialog.svelte.js";
  import { kr, formatDate, formatTime } from "../../lib/format.js";
  import { toast } from "../../lib/toast.svelte.js";
  import { download } from "../../lib/download.js";
  import { harRett } from "../../lib/me.svelte.js";
  import Card from "../../components/Card.svelte";
  import LoadError from "../../components/LoadError.svelte";
  import YearPicker from "../../components/YearPicker.svelte";
  import { statementFilename } from "./periode.js";

  let { companyId } = $props();

  // Fristen er 31. januar året etter, så før mars gjelder fjoråret.
  const now = new Date();
  let year = $state(now.getMonth() < 2 ? now.getFullYear() - 1 : now.getFullYear());
  let data = $state(null); // null = laster, { error } = feilet
  let sending = $state(false);
  let kanSende = $derived(harRett(companyId, "LONN_KJOR"));
  let alle = $derived(harRett(companyId, "LONNSSLIPP_LES_ALLE"));

  const base = () => "/companies/" + companyId + "/payroll/statements";

  async function last() {
    const y = year;
    data = null;
    try {
      const svar = await api(base() + "?ar=" + y);
      if (y === year) data = svar;
    } catch (error) {
      if (y === year) data = { error: error.message };
    }
  }
  $effect(() => {
    companyId;
    year;
    last();
  });

  async function send(s) {
    const ok = await bekreft(
      "Sende sammenstillingen for " + year + " til " + s.navn + " på " + s.epost + "?" +
        // A leaver's linked address may be a work mailbox they no longer read.
        (s.sluttet
          ? " " + s.navn + " har sluttet: sjekk at adressen fortsatt er i bruk, ellers last ned PDF-en og send den selv."
          : ""),
      { tittel: "Send sammenstilling", ok: "Send" },
    );
    if (!ok || sending) return;
    sending = true;
    try {
      await post(base() + "/" + year + "/" + s.employee_id + "/send", {});
      toast("Sammenstillingen er sendt til " + s.epost, true);
    } catch (error) {
      toast(error.message, false);
    } finally {
      sending = false;
    }
    await last();
  }
</script>

<Card title={alle ? "Sammenstilling til de ansatte" : "Din sammenstilling"}>
  <div class="flex flex-wrap items-center gap-3">
    <YearPicker bind:year />
    <p class="text-sm opacity-70">
      {#if alle}
        Hver ansatt skal ha sin innen 31. januar {year + 1}. Tallene er det a-meldingene rapporterte.
      {:else}
        Det arbeidsgiveren har rapportert om deg i a-meldingene for {year}.
      {/if}
    </p>
  </div>

  {#if data?.error}
    <LoadError error={data.error} retry={last} />
  {:else if !data}
    <span class="loading loading-spinner loading-md" aria-label="Laster sammenstillingene"></span>
  {:else}
    {#if data.ikke_rapporterte_kjoringer.length}
      <div role="alert" class="alert alert-warning text-sm">
        Lønn utbetalt {data.ikke_rapporterte_kjoringer.map(formatDate).join(", ")} er ikke riktig
        meldt i a-meldingen ennå, så tallene her er ikke endelige. Send a-meldingen først.
      </div>
    {/if}
    {#if !data.sammenstillinger.length}
      <p class="text-sm opacity-70">Ingen a-melding med inntekt er levert for {year}.</p>
    {:else}
      {#if alle && !data.utsending_mulig}
        <p class="text-xs opacity-70">E-post er ikke satt opp på denne serveren, så last ned PDF-ene og gi dem videre.</p>
      {/if}
      <table class="table table-sm">
        <caption class="sr-only">Sammenstillinger for {year}</caption>
        <thead>
          <tr>
            <th scope="col">Ansatt</th>
            <th scope="col" class="text-right">Trekkpliktig inntekt</th>
            <th scope="col" class="text-right">Forskuddstrekk</th>
            <th scope="col" class="text-right">Feriepengegrunnlag</th>
            <th scope="col"><span class="sr-only">Handlinger</span></th>
          </tr>
        </thead>
        <tbody>
          {#each data.sammenstillinger as s (s.employee_id)}
            <tr>
              <td>
                {s.navn}
                {#if s.fodselsdato}<div class="text-xs opacity-70">født {formatDate(s.fodselsdato)}</div>{/if}
              </td>
              <td class="text-right whitespace-nowrap tabular-nums">{kr(s.trekkpliktig_ore)}</td>
              <td class="text-right whitespace-nowrap tabular-nums">{kr(s.forskuddstrekk_kr * 100)}</td>
              <td class="text-right whitespace-nowrap tabular-nums">{kr(s.feriepengegrunnlag_ore)}</td>
              <td class="text-right whitespace-nowrap">
                <!-- Endepunktet krever bearer-token, så download() henter og lagrer. -->
                <button
                  class="btn btn-ghost btn-xs"
                  aria-label={"Sammenstilling " + year + " for " + s.navn + " som PDF"}
                  onclick={() => download(base() + "/" + year + "/" + s.employee_id, statementFilename(year, s.navn))}
                  >PDF</button
                >
                {#if kanSende && data.utsending_mulig && s.epost}
                  <button class="btn btn-ghost btn-xs" disabled={sending} onclick={() => send(s)}>
                    {s.utsendelser.length ? "Send igjen" : "Send på e-post"}
                  </button>
                {:else if kanSende && data.utsending_mulig}
                  <span class="text-xs opacity-60" title="Sendes bare til den ansattes egen innlogging">
                    ikke koblet til portalbruker
                  </span>
                {/if}
                {#if s.utsendelser.length}
                  {@const siste = s.utsendelser[s.utsendelser.length - 1]}
                  <span class="text-xs opacity-60" title={"Sendt av " + siste.sent_by + " til " + siste.to}>
                    sendt {formatTime(siste.sent_at)}
                  </span>
                {/if}
                {#if s.endret_etter_utsendelse}
                  <span class="badge badge-warning badge-sm" title="En a-melding er levert etter at den ble sendt">
                    endret — send på nytt
                  </span>
                {/if}
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
    {/if}
  {/if}
</Card>
