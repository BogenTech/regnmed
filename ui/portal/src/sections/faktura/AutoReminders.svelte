<script>
  // Automatisk purring (#68): av til en administrator slår den på, og da
  // med grenser. Det maskinen ikke sender selv, står her med grunnen, så
  // et menneske kan ta det. Serveren avgjør alt; dette viser listen.
  import { untrack } from "svelte";
  import { send } from "../../lib/api.js";
  import { kr, parseKr, formatDate, formatTime } from "../../lib/format.js";
  import { harRett } from "../../lib/me.svelte.js";
  import { toast } from "../../lib/toast.svelte.js";
  import { bekreft } from "../../lib/dialog.svelte.js";
  import Card from "../../components/Card.svelte";
  import { STEP_LABEL, splitDue, reviewHref } from "./autoReminders.js";

  let { companyId, automatic, onDone } = $props();

  const url = $derived("/companies/" + companyId + "/reminders/automatic");
  let policy = $derived(automatic.policy);
  let active = $derived(!!policy?.active);
  let mayChange = $derived(harRett(companyId, "SELSKAP_ADMIN"));
  let lists = $derived(splitDue(automatic.due));
  let lastFailed = $derived(automatic.last_run?.result?.failed || []);

  // The form. Defaults leave each deadline (14 days) room to pass.
  const start = untrack(() => automatic.policy);
  const step = (days, standard) => ({ on: start ? days != null : true, days: days ?? standard });
  let reminder = $state(step(start?.reminder_days, 3));
  let demand = $state(step(start?.demand_days, 18));
  let notice = $state(step(start?.collection_notice_days, 33));
  let limit = $state(kr(start?.max_amount_ore ?? 1000000));
  let preview = $state(null);
  let busy = $state(false);

  // What is turned on must be what was shown.
  $effect(() => {
    void [reminder.on, reminder.days, demand.on, demand.days, notice.on, notice.days, limit];
    untrack(() => (preview = null));
  });

  function body(on) {
    return {
      active: on,
      reminder_days: reminder.on ? reminder.days : null,
      demand_days: demand.on ? demand.days : null,
      collection_notice_days: notice.on ? notice.days : null,
      max_amount_ore: parseKr(limit),
    };
  }

  async function put(query, on) {
    if (busy) return null;
    let request;
    try {
      request = body(on);
    } catch {
      toast("Skriv beløpsgrensen i kroner, f.eks. 10 000", false);
      return null;
    }
    busy = true;
    try {
      return await send("PUT", url + query, request);
    } catch (error) {
      toast(error.message, false);
      return null;
    } finally {
      busy = false;
    }
  }

  async function review(event) {
    event.preventDefault();
    const answer = await put("?preview=true", true);
    if (answer) preview = splitDue(answer.due);
  }

  async function turnOn() {
    if (!(await put("", true))) return;
    toast(active ? "Endringene er lagret" : "Automatisk purring er på", true);
    onDone();
  }

  async function turnOff() {
    const ok = await bekreft("Ingen purringer sendes av seg selv etter dette. Du kan fortsatt purre fra hver faktura.", {
      tittel: "Slå av automatisk purring",
      ok: "Slå av",
    });
    if (!ok) return;
    // The stored choices, not half-edited ones.
    const { created_by: _by, created_at: _at, ...stored } = policy;
    try {
      await send("PUT", url, { ...stored, active: false });
      toast("Automatisk purring er av", true);
      onDone();
    } catch (error) {
      toast(error.message, false);
    }
  }
</script>

{#snippet rows(items, caption)}
  <table class="table table-sm">
    <caption class="sr-only">{caption}</caption>
    <thead>
      <tr>
        <th scope="col">Faktura</th>
        <th scope="col">Steg</th>
        <th scope="col" class="hidden sm:table-cell">Forfalt</th>
        <th scope="col" class="text-right">Utestående</th>
      </tr>
    </thead>
    <tbody>
      {#each items as d (d.invoice_id)}
        <tr>
          <td>
            <a class="link" href={reviewHref(companyId, d)}>{d.invoice_no} {d.party_name}</a>
            {#each d.holds as h (h.reason)}
              <span class="block text-sm opacity-70">{h.description}</span>
            {/each}
          </td>
          <td>{STEP_LABEL[d.steg] || d.steg}</td>
          <td class="hidden sm:table-cell whitespace-nowrap">{formatDate(d.due_date)}</td>
          <td class="text-right tabular-nums whitespace-nowrap">{kr(d.remaining_ore)}</td>
        </tr>
      {/each}
    </tbody>
  </table>
{/snippet}

{#snippet stepRow(label, help, value, min)}
  <div class="flex flex-wrap items-center gap-x-3 gap-y-1">
    <label class="label cursor-pointer gap-2 text-base-content sm:w-56">
      <input type="checkbox" class="checkbox checkbox-sm" bind:checked={value.on} />
      <span>{label}</span>
    </label>
    <label class="flex items-center gap-2 text-sm">
      <input
        type="number"
        class="input input-sm w-20"
        {min}
        max="365"
        required={value.on}
        disabled={!value.on}
        aria-label={label + ", dager etter forfall"}
        bind:value={value.days}
      />
      <span>dager etter forfall</span>
    </label>
    <p class="text-sm opacity-70 basis-full">{help}</p>
  </div>
{/snippet}

{#if active}
  {#if automatic.last_run?.status === "failed"}
    <div class="alert alert-warning mb-6" role="alert">
      <span>Forrige kjøring feilet: {automatic.last_run.error}</span>
    </div>
  {:else if lastFailed.length}
    <div class="alert alert-warning mb-6" role="alert">
      <span>
        Forrige kjøring sendte ikke alt, og prøver igjen neste gang:
        {lastFailed.map((f) => "faktura " + f.invoice_no + " (" + f.error + ")").join(", ")}
      </span>
    </div>
  {/if}

  <Card title="Venter på deg">
    {#if lists.waiting.length}
      <p class="text-sm opacity-70">Disse sender regnmed ikke selv. Åpne fakturaen, se over og send.</p>
      {@render rows(lists.waiting, "Purringer som må ses over, med grunnen.")}
    {:else}
      <p class="opacity-70">Ingen purringer trenger deg nå.</p>
    {/if}
  </Card>

  <Card title="Sendes ved neste kjøring">
    <p class="text-sm opacity-70">
      {#if automatic.next_run}
        Neste kjøring er {formatTime(automatic.next_run)}.
      {:else}
        Den daglige kjøringen er satt på pause.
      {/if}
      {#if automatic.last_run?.status === "done"}
        Forrige kjøring sendte {automatic.last_run.result?.sent ?? 0}.
      {/if}
    </p>
    {#if lists.ready.length}
      {@render rows(lists.ready, "Purringer som går ut av seg selv ved neste kjøring.")}
    {:else}
      <p class="opacity-70">Ingen purringer er klare.</p>
    {/if}
  </Card>

  {#if lists.paused.length}
    <Card title="Unntatt">
      {@render rows(lists.paused, "Fakturaer som er unntatt fra automatisk purring.")}
    </Card>
  {/if}
{/if}

<Card title="Automatisk purring">
  <p>
    {#if active}
      På siden {formatDate(policy.created_at)}, satt av {policy.created_by}.
    {:else}
      Av. Slår du den på, sender regnmed purringer på e-post til kundene dine hver morgen, uten at du trykker på noe.
    {/if}
  </p>
  <ul class="list-disc pl-5 text-sm opacity-70">
    <li>Hvert steg gir kunden 14 dagers frist, og neste steg venter til fristen er ute.</li>
    <li>Inkassovarsel sendes aldri av seg selv.</li>
    <li>Er bankdataene eldre enn tre dager, venter purringene. Kunden kan jo ha betalt.</li>
    <li>En enkelt faktura kan unntas fra fakturasiden, for eksempel når kunden bestrider kravet.</li>
  </ul>

  {#if mayChange}
    <form class="grid gap-4 max-w-xl mt-2" onsubmit={review}>
      {@render stepRow("Betalingspåminnelse", "Gebyrfri.", reminder, 1)}
      {@render stepRow("Purring", "Med purregebyr, høyeste lovlige sats på sendedatoen.", demand, 14)}
      {@render stepRow("Inkassovarsel", "Legges under «Venter på deg». Du sender det selv.", notice, 14)}
      <label class="fieldset">
        <span class="fieldset-legend">Beløpsgrense (kr)</span>
        <input class="input w-48" inputmode="decimal" required bind:value={limit} />
        <span class="label whitespace-normal">Er mer enn dette utestående på fakturaen, må du se over purringen.</span>
      </label>
      <div class="flex flex-wrap gap-2">
        <button class="btn {preview ? '' : 'btn-primary'}" disabled={busy}>Se hva som blir sendt</button>
        {#if active}
          <button type="button" class="btn btn-ghost" onclick={turnOff}>Slå av</button>
        {/if}
      </div>
    </form>

    <div aria-live="polite">
      {#if preview}
        <div class="border-t border-base-300 mt-4 pt-4 grid gap-3">
          <p>
            <b>{preview.ready.length}</b>
            {preview.ready.length === 1 ? "purring går" : "purringer går"} ut ved neste kjøring, og
            <b>{preview.waiting.length}</b>
            venter på deg.
          </p>
          {#if preview.ready.length}
            {@render rows(preview.ready, "Purringer som går ut ved første kjøring.")}
          {/if}
          {#if preview.waiting.length}
            <h3 class="font-semibold">Venter på deg</h3>
            {@render rows(preview.waiting, "Purringer som må ses over, med grunnen.")}
          {/if}
          <div>
            <button class="btn btn-primary" disabled={busy} onclick={turnOn}>
              {active ? "Lagre endringene" : "Slå på automatisk purring"}
            </button>
          </div>
        </div>
      {/if}
    </div>
  {:else}
    <p class="text-sm opacity-70">Bare en administrator kan slå den av og på.</p>
  {/if}
</Card>
