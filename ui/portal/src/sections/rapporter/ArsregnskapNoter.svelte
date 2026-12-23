<script>
  // The notes to the annual accounts (docs/aarsregnskap.md): a draft the
  // server writes from the ledger, edited here and filed as a PDF. The
  // server finds the blanks and tells when the figures have moved.
  import { onMount } from "svelte";
  import { api } from "../../lib/api.js";
  import { formatTime } from "../../lib/format.js";
  import { download } from "../../lib/download.js";
  import { harRett } from "../../lib/me.svelte.js";
  import { toast } from "../../lib/toast.svelte.js";
  import { bekreft } from "../../lib/dialog.svelte.js";
  import { vaktUlagret } from "../../lib/ulagret.js";

  let { companyId, year, saved = $bindable(false), dirty = $bindable(false) } = $props();

  let data = $state(null);
  let notes = $state([]);
  let working = $state(false);
  let error = $state(null);
  let list = $state(null);
  let nextId = 0;

  const path = $derived("/companies/" + companyId + "/reports/arsregnskap/noter");
  const canEdit = $derived(harRett(companyId, "ARSREGNSKAP_SEND"));
  const offered = $derived((data?.valgfrie ?? []).filter((v) => !notes.some((n) => n.tittel === v.tittel)));
  const changed = $derived(data?.lagret?.endret_siden ?? []);
  const blank = (n) => n.tekst.includes("[FYLL UT");

  const row = (n) => ({ id: nextId++, tittel: n.tittel, tekst: n.tekst });

  async function load(id, y) {
    const answer = await api(path + "?year=" + y);
    if (id !== companyId || y !== year) return;
    data = answer;
    notes = (answer.lagret?.noter ?? answer.forslag).map(row);
    saved = !!answer.lagret;
    dirty = false;
  }
  $effect(() => {
    const [id, y] = [companyId, year];
    data = error = null;
    saved = dirty = false;
    load(id, y).catch((e) => (error = e.message));
  });
  onMount(() => vaktUlagret({ ulagret: () => dirty, melding: "Endringene i notene er ikke lagret." }));

  async function save(event) {
    event.preventDefault();
    working = true;
    try {
      await api(path, {
        method: "PUT",
        headers: { "content-type": "application/json" },
        // The suggestion on screen goes along: if the books moved while the
        // person wrote, the server can still tell.
        body: JSON.stringify({
          year,
          noter: notes.map(({ tittel, tekst }) => ({ tittel, tekst })),
          forslag: data.forslag,
        }),
      });
      await load(companyId, year);
      toast("Notene er lagret.", true);
    } catch (e) {
      toast(e.message, false);
    } finally {
      working = false;
    }
  }

  function add(note) {
    const added = row(note);
    notes.push(added);
    dirty = true;
    queueMicrotask(() => list?.querySelector("#note-" + added.id)?.focus());
  }

  function move(i, by) {
    [notes[i], notes[i + by]] = [notes[i + by], notes[i]];
    dirty = true;
  }

  async function remove(i) {
    if (!(await bekreft("Noten «" + notes[i].tittel + "» fjernes.", { tittel: "Fjerne noten?", ok: "Fjern", farlig: true }))) return;
    notes.splice(i, 1);
    dirty = true;
  }

  // One note back to what the ledger says today.
  function refresh(i, suggestion) {
    notes[i].tekst = suggestion.tekst;
    dirty = true;
  }

  async function restart() {
    const ok = await bekreft("Alt du har skrevet i notene, erstattes med et nytt utkast fra regnskapet.", {
      tittel: "Lage nytt utkast?",
      ok: "Lag nytt utkast",
      farlig: true,
    });
    if (!ok) return;
    notes = data.forslag.map(row);
    dirty = true;
  }
</script>

<section class="mt-6 grid gap-3" aria-labelledby="arsregnskap-noter">
  <h3 id="arsregnskap-noter" class="font-semibold">Noter</h3>
  {#if error}
    <p class="text-error" role="alert">Notene kunne ikke hentes: {error}</p>
  {:else if !data}
    <span class="loading loading-dots loading-sm" aria-label="Henter notene"></span>
  {:else if !canEdit && !data.lagret}
    <p class="text-sm opacity-80">Notene er ikke skrevet ennå.</p>
  {:else}
    <p class="text-sm opacity-80 max-w-xl">
      {#if data.lagret}
        Lagret av {data.lagret.av}, {formatTime(data.lagret.tidspunkt)}.
      {:else}
        Dette er et utkast fra regnskapet. Se over teksten, fyll ut det som mangler, og lagre.
      {/if}
      Du er ansvarlig for at notene er riktige og fullstendige.
    </p>
    {#if changed.length}
      <div role="alert" class="alert alert-soft alert-warning">
        <p>Regnskapet er endret etter at notene ble lagret. Se over og lagre på nytt: {changed.join(", ")}.</p>
      </div>
    {/if}
    <form class="grid gap-4" onsubmit={save}>
      <fieldset class="contents" disabled={working || !canEdit}>
        <ol class="grid gap-4" bind:this={list}>
          {#each notes as n, i (n.id)}
            {@const suggestion = data.forslag.find((f) => f.tittel === n.tittel)}
            <li class="grid gap-2 border border-base-300 rounded-box p-3">
              <div class="flex flex-wrap items-center gap-2">
                <span class="font-medium">Note {i + 1}</span>
                <input
                  id={"note-" + n.id}
                  class="input input-sm grow min-w-40"
                  aria-label={"Tittel på note " + (i + 1)}
                  required
                  maxlength="80"
                  bind:value={n.tittel}
                  oninput={() => (dirty = true)}
                />
                {#if canEdit}
                  <div class="flex gap-1">
                    <button type="button" class="btn btn-ghost btn-sm" disabled={i === 0} onclick={() => move(i, -1)} aria-label={"Flytt note " + (i + 1) + " opp"}>↑</button>
                    <button type="button" class="btn btn-ghost btn-sm" disabled={i === notes.length - 1} onclick={() => move(i, 1)} aria-label={"Flytt note " + (i + 1) + " ned"}>↓</button>
                    <button type="button" class="btn btn-ghost btn-sm" onclick={() => remove(i)} aria-label={"Fjern note " + (i + 1)}>Fjern</button>
                  </div>
                {/if}
              </div>
              <textarea
                class="textarea field-sizing-content min-h-20 w-full font-mono text-sm"
                aria-label={"Tekst i note " + (i + 1)}
                aria-describedby={blank(n) ? "mangler-" + n.id : undefined}
                required
                rows={Math.min(14, n.tekst.split("\n").length + 2)}
                bind:value={n.tekst}
                oninput={() => (dirty = true)}
              ></textarea>
              {#if blank(n)}
                <p id={"mangler-" + n.id} class="text-sm text-warning">
                  Bytt ut det som står i [FYLL UT: …].
                </p>
              {/if}
              {#if canEdit && changed.includes(n.tittel) && suggestion && suggestion.tekst !== n.tekst}
                <div>
                  <button type="button" class="btn btn-sm" onclick={() => refresh(i, suggestion)}>Bruk nye tall fra regnskapet</button>
                </div>
              {/if}
            </li>
          {/each}
        </ol>
        {#if canEdit}
          <p class="text-sm opacity-70">
            En linje med | blir en rad i en tabell. Notene skal stå i samme rekkefølge som postene i regnskapet.
          </p>
          {#if offered.length}
            <div>
              <h4 class="font-medium">Gjelder noe av dette selskapet?</h4>
              <p class="text-sm opacity-80">Regnskapet viser det ikke. Er svaret ja, skal det stå i en note.</p>
              <ul class="grid gap-1 mt-2">
                {#each offered as o (o.tittel)}
                  <li class="flex flex-wrap items-center gap-2 text-sm">
                    <button type="button" class="btn btn-xs" onclick={() => add(o)} aria-label={"Legg til noten " + o.tittel}>Legg til</button>
                    {o.sporsmal}
                  </li>
                {/each}
              </ul>
            </div>
          {/if}
          <div class="flex flex-wrap gap-2">
            <button class="btn btn-primary btn-sm" aria-busy={working}>Lagre notene</button>
            <button type="button" class="btn btn-sm" onclick={() => add({ tittel: "", tekst: "" })}>Egen note</button>
            {#if data.lagret}
              <button type="button" class="btn btn-ghost btn-sm" onclick={restart}>Lag nytt utkast</button>
            {/if}
          </div>
        {/if}
      </fieldset>
    </form>
    {#if data.lagret}
      <div>
        <button class="btn btn-sm" disabled={dirty} onclick={() => download(path + "?year=" + year + "&format=pdf", "noter-" + year + ".pdf")}>
          Last ned notene (PDF)
        </button>
        {#if dirty}<span class="text-sm opacity-70 ml-2">Lagre først.</span>{/if}
      </div>
    {/if}
  {/if}
</section>
