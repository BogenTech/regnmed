<script>
  // Fakturer en gruppe (#95): samme faktura til mange kunder i én
  // kjøring. «Forhåndsvis» lagrer planen og viser hvem som får hva uten
  // å utstede noe; «Utsted» gir hver kunde en vanlig faktura. En kunde
  // som feilet (f.eks. uten adresse) faktureres når kjøringen utstedes
  // på nytt, og ingen faktureres to ganger av samme kjøring. Sending
  // gjøres fra hver faktura, som ellers.
  import { untrack } from "svelte";
  import { api, post } from "../../lib/api.js";
  import { kr, formatDate, today, oreOrNull, parseAntall, antallStr } from "../../lib/format.js";
  import { toast } from "../../lib/toast.svelte.js";
  import { bekreft } from "../../lib/dialog.svelte.js";
  import Card from "../../components/Card.svelte";
  import { VAT_CODES } from "./invoiceMath.js";

  let { companyId, parties, runs, settings, onDone } = $props();

  let base = $derived("/companies/" + companyId + "/bulk-invoices");
  const addDays = (iso, n) => {
    const d = new Date(iso + "T12:00");
    d.setDate(d.getDate() + n);
    return d.toISOString().slice(0, 10);
  };
  const defaultVat = untrack(() => (settings?.mva_registrert ? "3" : "7"));

  // ---- Plan ----
  let search = $state("");
  let chosen = $state(new Set());
  let shown = $derived(
    parties.filter((p) => {
      const t = search.trim().toLowerCase();
      return !t || p.name.toLowerCase().includes(t) || p.party_no.includes(t);
    }),
  );
  let allShown = $derived(shown.length > 0 && shown.every((p) => chosen.has(p.party_no)));
  function toggle(no) {
    const next = new Set(chosen);
    next.has(no) ? next.delete(no) : next.add(no);
    chosen = next;
  }
  function toggleShown() {
    const next = new Set(chosen);
    for (const p of shown) allShown ? next.delete(p.party_no) : next.add(p.party_no);
    chosen = next;
  }

  let invoiceDate = $state(today());
  let dueTouched = $state(false);
  let dueSet = $state("");
  let dueDate = $derived(
    dueTouched ? dueSet : addDays(invoiceDate, untrack(() => settings?.forfall_dager ?? 14)),
  );
  let text = $state(untrack(() => settings?.fakturatekst || ""));
  let nextKey = 1;
  const blank = () => ({ key: nextKey++, description: "", quantity: "1", price: "", vat: defaultVat });
  let lines = $state([blank()]);

  let busy = $state(false);
  let run = $state(null); // the planned or issued run being shown

  async function preview(event) {
    event.preventDefault();
    if (!chosen.size) return toast("Velg minst én kunde", false);
    const real = lines.filter((l) => l.description.trim() || l.price.trim());
    if (!real.length) return toast("Legg til minst én linje", false);
    let body;
    try {
      body = real.map((l, i) => {
        const price = oreOrNull(l.price);
        if (price === null) throw new Error("Linje " + (i + 1) + ": skriv en pris");
        if (!l.description.trim()) throw new Error("Linje " + (i + 1) + ": skriv en beskrivelse");
        return {
          description: l.description.trim(),
          quantity_milli: parseAntall(l.quantity || "1"),
          unit_price_ore: price,
          vat_code: l.vat || null,
        };
      });
    } catch (error) {
      return toast(error.message, false);
    }
    busy = true;
    try {
      run = await post(base, {
        party_nos: [...chosen],
        invoice_date: invoiceDate,
        due_date: dueDate,
        tekst: text.trim() || null,
        lines: body,
      });
      onDone();
    } catch (error) {
      toast(error.message, false);
    }
    busy = false;
  }

  // ---- The run ----
  let pending = $derived(run ? run.recipients.filter((r) => !r.invoice_no) : []);
  let blocked = $derived(pending.filter((r) => !r.has_address).length);

  async function issue() {
    const n = pending.length;
    const ok = await bekreft(
      n + (n === 1 ? " faktura" : " fakturaer") + " på " + kr(run.gross_ore) + " kr inkl. mva utstedes med fakturadato " +
        formatDate(run.invoice_date) + "." + (blocked ? " " + blocked + " kunde" + (blocked === 1 ? "" : "r") + " mangler adresse og får ingen før adressen er fylt ut." : "") +
        " Utstedte fakturaer kan ikke endres; feil rettes med kreditnota. Ingenting sendes før du sender fakturaene.",
      { tittel: "Utstede fakturaene?", ok: "Utsted" },
    );
    if (!ok) return;
    busy = true;
    try {
      run = await post(base + "/" + run.run_id + "/issue", {});
      toast(
        run.issued + (run.issued === 1 ? " faktura er utstedt" : " fakturaer er utstedt") +
          (run.failed ? ", " + run.failed + " feilet" : ""),
        !run.failed,
      );
      onDone();
    } catch (error) {
      toast(error.message, false);
    }
    busy = false;
  }

  async function open(id) {
    try {
      run = await api(base + "/" + id);
    } catch (error) {
      toast(error.message, false);
    }
  }
</script>

{#if run}
  <Card title={"Kjøring med fakturadato " + formatDate(run.invoice_date)}>
    <p class="text-sm mb-2">
      Hver kunde får en faktura på <b>{kr(run.net_ore)} kr</b> + {kr(run.vat_ore)} kr mva =
      <b>{kr(run.gross_ore)} kr</b>, forfall {formatDate(run.due_date)}.
      {#if run.tekst}<span class="opacity-70">Tekst: «{run.tekst}»</span>{/if}
    </p>
    <ul class="text-sm mb-3 opacity-80">
      {#each run.lines as l, i (i)}
        <li>{l.description}: {antallStr(l.quantity_milli)} × {kr(l.unit_price_ore)} kr{l.vat_code ? ", mva " + (VAT_CODES[l.vat_code]?.label ?? l.vat_code) : ""}</li>
      {/each}
    </ul>
    <div class="overflow-x-auto">
      <table class="table table-sm">
        <thead><tr><th>Kunde</th><th>E-post</th><th>Status</th></tr></thead>
        <tbody>
          {#each run.recipients as r (r.party_no)}
            <tr>
              <td>{r.name} <span class="opacity-60">({r.party_no})</span></td>
              <td class="opacity-80">{r.email || "–"}</td>
              <td>
                {#if r.invoice_no}
                  <a class="link" href={"#/c/" + companyId + "/faktura/" + r.invoice_id}>Faktura {r.invoice_no}</a>
                {:else if r.error}
                  <span class="text-error">{r.error}</span>
                {:else if !r.has_address}
                  <span class="text-warning">Mangler adresse</span>
                {:else}
                  <span class="opacity-70">Klar</span>
                {/if}
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
    <div class="flex flex-wrap gap-2 mt-3">
      {#if pending.length}
        <button class="btn btn-sm btn-primary" disabled={busy} onclick={issue}>
          {#if busy}<span class="loading loading-spinner loading-xs"></span>{/if}
          Utsted {pending.length} {pending.length === 1 ? "faktura" : "fakturaer"}
        </button>
      {:else}
        <span class="text-sm text-success self-center">Alle i kjøringen er fakturert. Send fakturaene fra fakturalisten.</span>
      {/if}
      <button class="btn btn-sm btn-ghost" onclick={() => (run = null)}>Tilbake</button>
    </div>
  </Card>
{:else}
  <Card title="Fakturer en gruppe">
    <p class="text-sm opacity-70 mb-3">
      Samme faktura til mange kunder, f.eks. kontingent eller årsavgift. Du ser hvem som får hva før
      noe utstedes, og hver kunde får sin egen faktura med eget nummer og KID.
    </p>
    <form class="grid gap-4" onsubmit={preview}>
      <fieldset class="fieldset">
        <legend class="fieldset-legend">Kunder ({chosen.size} valgt)</legend>
        <div class="flex flex-wrap gap-2 items-center">
          <input class="input input-sm w-64" placeholder="Søk på navn eller nummer" aria-label="Søk i kundene" bind:value={search} />
          <button type="button" class="btn btn-sm" onclick={toggleShown} disabled={!shown.length}>
            {allShown ? "Fjern de viste" : "Velg alle viste (" + shown.length + ")"}
          </button>
        </div>
        <div class="max-h-64 overflow-y-auto border border-base-200 rounded-box mt-2">
          {#each shown as p (p.party_no)}
            <label class="flex items-center gap-2 px-3 py-1 text-sm cursor-pointer hover:bg-base-200">
              <input type="checkbox" class="checkbox checkbox-sm" checked={chosen.has(p.party_no)} onchange={() => toggle(p.party_no)} />
              {p.name} <span class="opacity-60">({p.party_no})</span>
            </label>
          {:else}
            <p class="px-3 py-2 text-sm opacity-70">Ingen kunder passer søket.</p>
          {/each}
        </div>
      </fieldset>

      <div class="grid gap-x-4 sm:grid-cols-2 max-w-md">
        <label class="fieldset">
          <span class="fieldset-legend">Fakturadato</span>
          <input type="date" class="input input-sm" bind:value={invoiceDate} />
        </label>
        <label class="fieldset">
          <span class="fieldset-legend">Forfall</span>
          <input
            type="date"
            class="input input-sm"
            value={dueDate}
            oninput={(e) => {
              dueSet = e.currentTarget.value;
              dueTouched = true;
            }}
          />
        </label>
      </div>

      <fieldset class="fieldset">
        <legend class="fieldset-legend">Linjer (lik for alle)</legend>
        {#each lines as line, i (line.key)}
          <div class="grid gap-2 sm:grid-cols-[1fr_5rem_8rem_10rem_auto] items-end mb-2">
            <input class="input input-sm w-full" placeholder="Beskrivelse" aria-label={"Beskrivelse, linje " + (i + 1)} bind:value={line.description} />
            <input class="input input-sm w-full" inputmode="decimal" aria-label={"Antall, linje " + (i + 1)} bind:value={line.quantity} />
            <input class="input input-sm w-full" inputmode="decimal" placeholder="Pris (kr)" aria-label={"Pris i kroner, linje " + (i + 1)} bind:value={line.price} />
            <select class="select select-sm w-full" aria-label={"Mva, linje " + (i + 1)} bind:value={line.vat}>
              {#each Object.entries(VAT_CODES) as [code, v] (code)}
                <option value={code}>{v.label}</option>
              {/each}
            </select>
            <button type="button" class="btn btn-sm btn-ghost" aria-label={"Fjern linje " + (i + 1)} disabled={lines.length === 1} onclick={() => (lines = lines.filter((l) => l.key !== line.key))}>✕</button>
          </div>
        {/each}
        <button type="button" class="btn btn-sm w-fit" onclick={() => (lines = [...lines, blank()])}>Legg til linje</button>
      </fieldset>

      <label class="fieldset max-w-xl">
        <span class="fieldset-legend">Tekst på fakturaene (valgfritt)</span>
        <textarea class="textarea textarea-sm w-full" rows="2" maxlength="2000" bind:value={text}></textarea>
      </label>

      <div>
        <button class="btn btn-sm btn-primary" disabled={busy}>
          {#if busy}<span class="loading loading-spinner loading-xs"></span>{/if}
          Forhåndsvis
        </button>
        <span class="text-sm opacity-70 ml-2">Ingenting utstedes før du har sett listen.</span>
      </div>
    </form>
  </Card>

  {#if runs.length}
    <Card title="Tidligere kjøringer">
      <table class="table table-sm">
        <thead><tr><th>Fakturadato</th><th>Fakturert</th><th>Laget av</th><th></th></tr></thead>
        <tbody>
          {#each runs as r (r.run_id)}
            <tr>
              <td>{formatDate(r.invoice_date)}</td>
              <td>{r.invoiced} av {r.recipients}</td>
              <td>{r.created_by}</td>
              <td><button class="btn btn-xs" onclick={() => open(r.run_id)}>Åpne</button></td>
            </tr>
          {/each}
        </tbody>
      </table>
    </Card>
  {/if}
{/if}
