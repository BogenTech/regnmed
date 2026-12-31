<script>
  // Post a bank line that has no voucher, on one account or split over
  // several (a card or Vipps payout: the sales less the provider's fee). A row
  // can also be an issued invoice, for one payment of several invoices.
  import { tick } from "svelte";
  import { api, post } from "../../lib/api.js";
  import { kr, formatDate } from "../../lib/format.js";
  import { harRett } from "../../lib/me.svelte.js";
  import { toast } from "../../lib/toast.svelte.js";
  import KontoVelger from "../../components/KontoVelger.svelte";
  import { registeredOn } from "../hovedbok/privateMath.js";
  import { INCOME_VAT, PURCHASE_VAT } from "../hovedbok/wizardMath.js";
  import { invoiceAmount, leftToPlace, reportRows, rowAmounts, suggestInvoices } from "./splitMath.js";

  let { companyId, line, account, chart, onPosted } = $props();

  const base = $derived("/companies/" + companyId);
  const out = $derived(line.amount_ore < 0);
  const total = $derived(Math.abs(line.amount_ore));
  // VAT follows the day of the sale, not the day the money arrived.
  const registered = (r) => registeredOn(chart.registrations, r.date);

  const INVOICE = "faktura";
  let nextKey = 1;
  // Money out without a voucher is most often a bank fee (7700 "Andre
  // kostnader"). Money in is most often a customer paying, which belongs on
  // the invoice, so no account is guessed — 8050 here once booked a
  // customer's payment as interest income.
  // svelte-ignore state_referenced_locally
  let rows = $state([{ key: 0, out: line.amount_ore < 0, kind: "", vat: "", account: line.amount_ore < 0 ? "7700" : "", invoice: "", amount: null, date: line.booking_date }]);
  // svelte-ignore state_referenced_locally
  let text = $state(line.description || "");
  let busy = $state(false);
  let invoices = $state([]);
  let suggested = $state(null); // the invoices filled in for the user
  let report = $state(null); // the provider's payout report, with its file
  let dated = $state(false); // a date per row, for sales made earlier than the payout

  // Only money in pays an invoice.
  $effect(() => {
    if (out || !harRett(companyId, "FAKTURA_LES")) return;
    api(base + "/invoices?open=true")
      .then((r) => {
        invoices = r.invoices.filter((f) => f.remaining_ore > 0 && !f.is_credit_note);
        prefill();
      })
      .catch(() => {});
  });

  // Fills in the invoices the line names, unless the user has begun.
  function prefill() {
    const [first] = rows;
    if (rows.length > 1 || first.kind || first.account || first.amount !== null) return;
    const picked = suggestInvoices(invoices, line);
    if (!picked.length) return;
    rows = picked.map((f) => ({ ...newRow(INVOICE), invoice: f.invoice_id, amount: picked.length > 1 ? kr(f.remaining_ore) : null }));
    suggested = rows.map((r) => r.invoice).join();
  }

  let amounts = $derived(rowAmounts(rows, total));
  let left = $derived(leftToPlace(rows, total));
  let split = $derived(rows.length > 1);
  // An invoice is paid the day the money arrives.
  const earlier = (r) => r.kind !== INVOICE && r.date < line.booking_date;
  let ready = $derived(rows.every((r) => (r.kind === INVOICE ? r.invoice : r.account.trim() && r.date)) && left === 0 && amounts.every(Boolean));

  const invoiceOf = (r) => (r.kind === INVOICE ? invoices.find((f) => f.invoice_id === r.invoice) : undefined);
  const freeInvoices = (r) => invoices.filter((f) => !rows.some((x) => x !== r && x.kind === INVOICE && x.invoice === f.invoice_id));

  // `out` on a row: money out, as a fee held back from a payout is.
  const kindsFor = (r) => (r.out ? chart.veiviser?.kjop : chart.veiviser?.inntekt) || [];
  const accountName = (nr) => [...chart.kontoer, ...chart.standard].find((k) => k.number === nr.trim())?.name;
  const rowId = (name, r) => name + "-" + line.bank_transaction_id + "-" + r.key;

  function pickKind(r) {
    const k = kindsFor(r).find((k) => k.type === r.kind);
    if (!k) return (r.vat = "");
    r.account = k.konto;
    r.vat = registered(r) ? k.vat_code || "" : "";
  }

  const newRow = (kind = "") => ({ key: nextKey++, out, kind, vat: "", account: "", invoice: "", amount: null, date: line.booking_date });

  // The invoice's open amount goes in, and money left over gets its own row.
  function pickInvoice(r) {
    const f = invoiceOf(r);
    if (!f) return;
    const ore = invoiceAmount(rows, rows.indexOf(r), total, f.remaining_ore);
    if (ore !== null) r.amount = kr(ore);
    if (leftToPlace(rows, total) !== 0) rows.push(newRow(freeInvoices().length ? INVOICE : ""));
    settle();
  }

  // A row that turns from sale to fee cannot keep the sale's kind and VAT.
  // Run when the field is left, not on every key. More refunds than sales is
  // still a sale.
  function settle() {
    amounts.forEach((ore, i) => {
      if (ore === null || rows[i].sale) return;
      const rowOut = ore < 0 ? !out : out;
      if (rows[i].out !== rowOut) Object.assign(rows[i], { out: rowOut, kind: "", vat: "" });
    });
  }

  async function addRow() {
    rows.forEach((r, i) => {
      if (r.amount === null) r.amount = kr(amounts[i]);
    });
    rows.push(newRow());
    await tick();
    // The row that held the rest is the one to change now.
    document.getElementById(rowId("belop", rows.at(-2)))?.select();
  }

  function removeRow(r) {
    rows = rows.filter((x) => x !== r);
    if (rows.length === 1) rows[0].amount = null;
    settle();
  }

  // The provider's report says what was sold and what the fee was. The kind
  // of sale, and so the VAT, is not in it.
  async function readReport(event) {
    const file = event.currentTarget.files[0];
    event.currentTarget.value = "";
    if (!file || busy) return;
    busy = true;
    try {
      const r = await api(base + "/bank/transactions/" + line.bank_transaction_id + "/payout-report", { method: "POST", body: file });
      report = { ...r, file };
      suggested = null;
      const read = reportRows(r, line.booking_date);
      dated = read.some((x) => x.date !== line.booking_date);
      rows = read.map(({ ore, type, date }) => {
        const sale = type === "sale";
        const row = { ...newRow(), sale, date, out: !sale && ore < 0, amount: read.length > 1 ? kr(ore) : null };
        if (type === "fee" && ore < 0) {
          row.kind = "gebyr";
          pickKind(row);
          row.account ||= "7700";
        }
        return row;
      });
      await tick();
      document.getElementById(rowId("type", rows[0]))?.focus();
    } catch (e) {
      toast(e.message, false);
    }
    busy = false;
  }

  // Never undoes the posting: the vouchers stand, and the file can be
  // attached to them by hand.
  async function attachReport(vouchers) {
    try {
      for (const v of vouchers) await api(base + "/vouchers/" + v.voucher_id + "/attachments?filename=" + encodeURIComponent(report.file.name), {
        method: "POST",
        headers: { "content-type": "text/csv" },
        body: report.file,
      });
      return true;
    } catch (e) {
      toast("Bilaget er bokført, men rapporten ble ikke lagt ved: " + e.message + " Legg den ved på bilaget.", false);
      return false;
    }
  }

  async function submit(event) {
    event.preventDefault();
    if (!ready || busy) return;
    busy = true;
    try {
      for (const nr of new Set(rows.filter((r) => r.kind !== INVOICE).map((r) => r.account.trim()))) {
        if (!chart.kontoer.some((k) => k.number === nr) && chart.standard.some((s) => s.number === nr)) {
          await post(base + "/accounts", { number: nr });
        }
      }
      const parts = rows.map((r, i) => ({
        ...(r.kind === INVOICE ? { invoice_id: r.invoice } : { konto: r.account.trim(), vat_code: r.vat || null, dato: earlier(r) ? r.date : null }),
        belop_ore: out ? -amounts[i] : amounts[i],
      }));
      const r = await post(
        base + "/bank/transactions/" + line.bank_transaction_id + "/post",
        split || rows[0].kind === INVOICE || earlier(rows[0]) ? { linjer: parts, tekst: text.trim() } : { konto: parts[0].konto, vat_code: parts[0].vat_code, tekst: text.trim() },
      );
      const vouchers = [...r.earlier, r];
      const done = "Bokført som bilag " + vouchers.map((v) => v.voucher).join(" og ") + " og koblet";
      if (!report) toast(done, true);
      else if (await attachReport(vouchers)) toast(done + ", med rapporten som vedlegg", true);
      onPosted();
    } catch (e) {
      toast(e.message, false);
    }
    busy = false;
  }
</script>

<form class="grid gap-3" onsubmit={submit}>
  {#if suggested === rows.map((r) => r.invoice).join()}
    <p class="text-sm" role="status">
      Forslag: bankteksten og beløpet passer med {rows.length === 1 ? "denne fakturaen" : "disse fakturaene"}. Se over før du bokfører.
    </p>
  {/if}
  {#if report}
    <div class="text-sm" role="status">
      <p>
        {report.provider}-rapporten: salg {kr(report.sales_ore)} kr{#if report.refunds_ore}, refusjoner {kr(report.refunds_ore)} kr{/if}{#if report.fees_ore}, gebyr {kr(report.fees_ore)} kr{/if}{#if report.other_ore}, annet {kr(report.other_ore)} kr{/if}. Velg hva salget var. Rapporten legges ved bilaget.
      </p>
    </div>
  {/if}
  {#each rows as r, i (r.key)}
    <div
      class="flex flex-wrap items-end gap-3 {split ? 'border-b border-base-300 pb-3' : ''}"
      role="group"
      aria-label={split ? "Linje " + (i + 1) : "Kontering"}
    >
      {#if kindsFor(r).length}
        <label class="fieldset py-0 grow basis-52">
          <span class="fieldset-legend">Hva var dette?</span>
          <select id={rowId("type", r)} class="select w-full" bind:value={r.kind} onchange={() => pickKind(r)}>
            <option value="">Velg, eller skriv kontoen selv</option>
            {#if !r.out && invoices.length}<option value={INVOICE}>Innbetaling på faktura</option>{/if}
            {#each kindsFor(r) as k (k.type)}
              <option value={k.type}>{k.navn}</option>
            {/each}
          </select>
        </label>
      {/if}
      {#if r.kind === INVOICE}
        <label class="fieldset py-0 grow basis-52">
          <span class="fieldset-legend">Faktura</span>
          <select class="select w-full" bind:value={r.invoice} onchange={() => pickInvoice(r)}>
            <option value="">Velg faktura</option>
            {#each freeInvoices(r) as f (f.invoice_id)}
              <option value={f.invoice_id}>{f.invoice_no} {f.party_name}, {kr(f.remaining_ore)} kr</option>
            {/each}
          </select>
        </label>
      {:else}
        <div class="fieldset py-0 w-28">
          <label class="fieldset-legend" for={rowId("konto", r)}>Konto</label>
          <KontoVelger id={rowId("konto", r)} kontoer={chart.kontoer} standard={chart.standard} bind:value={r.account} cls="input w-full" />
        </div>
        {#if registered(r)}
          <label class="fieldset py-0 w-40">
            <span class="fieldset-legend">Mva</span>
            <select class="select w-full" bind:value={r.vat}>
              {#each r.out ? PURCHASE_VAT : INCOME_VAT as [code, label] (code)}
                <option value={code}>{label}</option>
              {/each}
            </select>
          </label>
        {/if}
      {/if}
      {#if dated && r.kind !== INVOICE}
        <label class="fieldset py-0 w-40">
          <span class="fieldset-legend">Føres på dato</span>
          <input type="date" class="input w-full" max={line.booking_date} bind:value={r.date} onchange={() => registered(r) || (r.vat = "")} required />
        </label>
      {/if}
      {#if split}
        <div class="fieldset py-0 w-28">
          <label class="fieldset-legend" for={rowId("belop", r)}>Beløp</label>
          <input
            id={rowId("belop", r)}
            class="input w-full text-right tabular-nums {amounts[i] === null ? 'input-error' : ''}"
            value={r.amount ?? kr(amounts[i])}
            oninput={(e) => (r.amount = e.currentTarget.value)}
            onchange={settle}
          />
        </div>
        <button type="button" class="btn btn-ghost btn-square" onclick={() => removeRow(r)} aria-label={"Fjern linje " + (i + 1)}>✕</button>
      {/if}
    </div>
  {/each}
  <div class="flex flex-wrap items-center gap-3">
    <button type="button" class="btn btn-sm" onclick={addRow}>{split ? "Legg til linje" : "Del på flere kontoer"}</button>
    {#if !out}
      <label class="btn btn-sm focus-within:outline-2 {busy ? 'btn-disabled' : ''}">
        Les oppgjørsrapport
        <input type="file" class="sr-only" accept=".csv" disabled={busy} onchange={readReport} />
      </label>
      {#if !dated}
        <button type="button" class="btn btn-sm" onclick={() => (dated = true)}>Salget var en annen dag</button>
      {/if}
    {/if}
    {#if split}
      <span class="text-sm tabular-nums {left ? 'text-warning' : 'opacity-70'}" role="status">
        {#if left}{kr(left)} kr igjen å fordele{:else if amounts.every(Boolean)}Går opp med banklinjen{:else}Hver linje må ha et beløp{/if}
      </span>
    {/if}
  </div>
  {#if split && !rows.every((r) => r.kind === INVOICE)}
    <p class="text-sm opacity-70">
      {#if out}
        Beløpene skal til sammen bli {kr(total)} kr.
      {:else}
        {#if !report}
          Er dette en utbetaling fra Vipps eller Stripe, kan du lese oppgjørsrapporten (CSV) i stedet for å skrive tallene. Ellers
          skriver du hele salget på én linje og gebyret med minus på en annen, og legger rapporten ved bilaget etterpå.
        {/if}
        Er salget fakturert, velger du «Innbetaling på faktura» i stedet for salg.
      {/if}
    </p>
  {/if}
  {#if dated}
    <p class="text-sm opacity-70" role="status">
      {#if rows.some(earlier)}
        Det som har en tidligere dato, får sitt eget bilag den dagen og står på 1570 til pengene kom {formatDate(line.booking_date)}.
        Slik havner salget i riktig mva-termin og år.
      {:else}
        Pengene kom {formatDate(line.booking_date)}. Er salget fra en tidligere mva-termin eller et tidligere år, velger du salgsdagen.
      {/if}
    </p>
  {/if}
  <div class="flex flex-wrap items-end gap-3">
    <div class="fieldset py-0 grow basis-60">
      <label class="fieldset-legend" for={"tekst-" + line.bank_transaction_id}>Tekst på bilaget</label>
      <input id={"tekst-" + line.bank_transaction_id} class="input w-full" bind:value={text} />
    </div>
    <button class="btn btn-primary" type="submit" disabled={!ready || busy}>
      {#if busy}<span class="loading loading-spinner loading-sm"></span>{/if}
      Bokfør og koble
    </button>
  </div>
  {#if !split && !dated}
    <p class="text-sm opacity-70">
      Bokføres {formatDate(line.booking_date)}: {kr(total)} kr {out ? "ut av" : "inn på"}
      {account} mot {#if invoiceOf(rows[0])}faktura {invoiceOf(rows[0]).invoice_no}, som har {kr(invoiceOf(rows[0]).remaining_ore)} kr utestående.{:else}{rows[0].account.trim() || "…"}{accountName(rows[0].account) ? " " + accountName(rows[0].account) : ""}{rows[0].vat
        ? ", mva-kode " + rows[0].vat + " skilt ut"
        : ", uten mva"}.{/if}
      {#if out}
        Har du kvitteringen, legg den i Bilag i stedet, så følger den bilaget.
      {:else if invoices.length}
        {#if rows[0].kind !== INVOICE}Er det en kunde som betaler, velg «Innbetaling på faktura».{/if}
      {:else}
        Er det en kunde som betaler, registrer innbetalingen på
        <a class="link" href={"#/c/" + companyId + "/faktura"}>fakturaen</a> i stedet, så kobles den her.
      {/if}
    </p>
  {/if}
</form>
