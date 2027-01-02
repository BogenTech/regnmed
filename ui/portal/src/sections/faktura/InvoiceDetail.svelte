<script>
  // Én faktura: hva den inneholder, hvor den står, og det ene naturlige
  // neste steget som primærknapp (send, purre). Alle handlinger på en
  // faktura bor her i stedet for som fem knapper per rad i listen.
  import { api, post } from "../../lib/api.js";
  import Traad from "../../components/Traad.svelte";
  import { kr, oreOrNull, parseKr, today, formatDate, antallStr } from "../../lib/format.js";
  import { harRett } from "../../lib/me.svelte.js";
  import { toast } from "../../lib/toast.svelte.js";
  import { bekreft, skjema } from "../../lib/dialog.svelte.js";
  import { download } from "../../lib/download.js";
  import { forgetInvoiceRoute, prepareInvoiceSend, sendInvoice } from "../../lib/utsendelse.js";
  import { dispatchStatus } from "../../lib/ehf.js";
  import { creditNoteText, discountText } from "./invoiceMath.js";
  import Card from "../../components/Card.svelte";
  import InvoiceStatus, { daysOverdue } from "./InvoiceStatus.svelte";
  import PurringForm from "./PurringForm.svelte";

  let { companyId, invoiceId, query = "" } = $props();

  // Arriving from the reminder list (#68): the form is open on that step.
  const suggestedStep = $derived(new URLSearchParams(query || "").get("purring"));

  let inv = $state(null);
  let error = $state(null);
  let sends = $state(null); // null = not known yet
  let showReminder = $state(false);

  const base = $derived("/companies/" + companyId + "/invoices/" + invoiceId);

  function load() {
    api(base)
      .then((r) => (inv = r))
      .catch((e) => (error = e.message));
    api(base + "/utsendelser")
      .then((r) => (sends = r.utsendelser.filter((u) => !u.reminder_id)))
      .catch(() => (sends = null));
  }

  $effect(() => {
    inv = null;
    error = null;
    sends = null;
    showReminder = !!suggestedStep;
    load();
  });

  // Recording a payment posts a voucher, so it needs both rights.
  let canRecordPayment = $derived(
    harRett(companyId, "FAKTURA_SKRIV") && harRett(companyId, "BILAG_BOKFOR"),
  );
  let refundable = $derived(!!inv && inv.is_credit_note && inv.remaining_ore < 0 && canRecordPayment);
  let payable = $derived(
    !!inv && !inv.is_credit_note && inv.remaining_ore > 0 && canRecordPayment,
  );

  // Tap på krav (#83): what is written off and not yet paid after all.
  let lossLeft = $derived(
    (inv?.tap || [])
      .filter((t) => !t.reversed)
      .reduce((sum, t) => sum + (t.kind === "write_off" ? t.amount_ore : -t.amount_ore), 0),
  );
  let recoverable = $derived(inv?.status === "written_off" && lossLeft > 0 && canRecordPayment);

  let title = $derived(inv ? (inv.is_credit_note ? "Kreditnota " : "Faktura ") + inv.invoice_no : "");
  let neverSent = $derived(sends !== null && sends.length === 0);

  // The single next step, named in words and offered as the primary
  // button.
  let next = $derived.by(() => {
    if (!inv) return null;
    // A reminder for an invoice the customer never received helps no one.
    if (inv.status === "overdue" && neverSent)
      return { text: "Fakturaen er forfalt, men er aldri sendt. Send den til kunden.", action: "send" };
    if (inv.status === "overdue")
      return { text: "Fakturaen er forfalt med " + daysOverdue(inv.due_date) + " dager. Send en purring.", action: "reminder" };
    if (inv.status === "open" && neverSent)
      return { text: "Fakturaen er ikke sendt ennå. Send den til kunden.", action: "send" };
    if (inv.status === "open")
      return {
        text:
          "Venter på betaling, forfall " + formatDate(inv.due_date) + "." +
          (!payable
            ? ""
            : inv.valuta
              ? " Når pengene er i banken, registrer dem her, så føres kursforskjellen."
              : " Kom pengene inn utenom bankavstemmingen (kontant, Vipps), registrer dem her."),
        action: payable ? "payment" : null,
      };
    if (inv.status === "paid")
      return { text: "Fakturaen er betalt" + (paidLate ? ", men etter forfall." : "."), action: null };
    if (inv.status === "credited") return { text: "Fakturaen er kreditert.", action: null };
    if (inv.status === "written_off")
      return {
        text:
          "Kravet er tapsført." +
          (recoverable ? " Kommer det likevel penger, registrer dem her, så tas mva-fradraget tilbake." : ""),
        action: recoverable ? "recovery" : null,
      };
    return { text: creditNoteText(inv), action: refundable ? "refund" : null };
  });

  async function moneyAccounts() {
    const accounts = await api("/companies/" + companyId + "/accounts")
      .then((a) => (a.kontoer || []).filter((k) => k.active && /^19\d\d$/.test(k.number)))
      .catch(() => []);
    return accounts.length
      ? accounts.map((k) => [k.number, k.number + " " + k.name])
      : [["1920", "1920 Bankinnskudd"]];
  }

  const defaultAccount = (choices) => (choices.some(([n]) => n === "1920") ? "1920" : choices[0][0]);

  // A refund on a credit note is the same form and the same booking as a
  // payment on an invoice, with the money going out. Only the words differ.
  const settlementWords = (invoice) =>
    invoice.is_credit_note
      ? {
          url: "/refunds",
          ok: "Registrer tilbakebetaling",
          title: "Registrer tilbakebetaling på kreditnota " + invoice.invoice_no,
          confirm: "Bokføre tilbakebetalingen på kreditnota " + invoice.invoice_no + "?",
          amount: "Beløp dere betalte tilbake",
          kroner: "Beløp ut av konto (kr)",
          account: "Pengene gikk ut fra",
          open: "Kunden har til gode ",
          part: "Dere kan også betale tilbake en del av det.",
          done: "Kreditnotaen er da gjort opp.",
          posted: "Tilbakebetalingen",
          against: "kreditnotaen",
        }
      : {
          url: "/payments",
          ok: "Registrer innbetaling",
          title: "Registrer innbetaling på faktura " + invoice.invoice_no,
          confirm: "Bokføre innbetalingen på faktura " + invoice.invoice_no + "?",
          amount: "Beløp kunden betalte",
          kroner: "Beløp inn på konto (kr)",
          account: "Pengene kom inn på",
          open: "Utestående er ",
          part: "Et mindre beløp er en delbetaling.",
          done: "Fakturaen er da betalt.",
          posted: "Innbetalingen",
          against: "fakturaen",
        };

  // In currency the person states two amounts: what the money settles, and
  // the kroner that reached the bank. The server answers the exchange
  // difference (?preview=true books nothing), and only a yes posts it.
  async function recordCurrencyPayment() {
    // Held from the start: Back while a dialog is open changes `inv` and `base`.
    const invoice = inv;
    const words = settlementWords(invoice);
    const url = base + words.url;
    const openOre = Math.abs(invoice.remaining_ore);
    const code = invoice.valuta;
    const choices = await moneyAccounts();
    let answer = {
      dato: today(),
      valutabelop: kr(invoice.remaining_valuta_cent),
      belop: "",
      konto: defaultAccount(choices),
    };
    let problem = null;
    // Back to the form, with what was typed, until it is booked, dropped or
    // the page is left (which answers the question below with no).
    const address = location.hash;
    while (location.hash === address) {
      answer = await skjema(
        words.title,
        [
          { navn: "dato", etikett: "Betalt dato", type: "date", standard: answer.dato },
          {
            navn: "valutabelop",
            etikett: words.amount + " (" + code + ")",
            standard: answer.valutabelop,
            hjelp: words.open + kr(invoice.remaining_valuta_cent) + " " + code + ". " + words.part,
          },
          {
            navn: "belop",
            etikett: words.kroner,
            standard: answer.belop,
            hjelp: "Kronebeløpet på kontoutskriften. Det utestående er bokført til " + kr(openOre) + " kr.",
          },
          { navn: "konto", etikett: words.account, type: "select", standard: answer.konto, valg: choices },
        ],
        { ok: "Se kursforskjellen", melding: problem ?? "Ingenting bokføres før du har sett kursforskjellen." },
      );
      if (!answer) return;
      const cent = oreOrNull(answer.valutabelop);
      const ore = oreOrNull(answer.belop);
      if (cent === null || ore === null) {
        problem = "Skriv begge beløpene som tall, f.eks. 1250 eller 99,50.";
        continue;
      }
      const body = { dato: answer.dato, valuta_cent: cent, belop_ore: ore, konto: answer.konto };
      try {
        const p = await post(url + "?preview=true", body);
        const difference =
          p.agio_ore > 0
            ? "Kursgevinsten på " + kr(p.agio_ore) + " kr føres på konto 8060."
            : p.agio_ore < 0
              ? "Kurstapet på " + kr(-p.agio_ore) + " kr føres på konto 8160."
              : "Det er ingen kursforskjell.";
        const rest = p.remaining_valuta_cent
          ? "Utestående etterpå er " + kr(p.remaining_valuta_cent) + " " + code + " (" + kr(Math.abs(p.remaining_ore)) + " kr)."
          : words.done;
        const ok = await bekreft(
          kr(cent) + " " + code + " ble til " + kr(ore) + " kr, kurs " +
            (ore / cent).toFixed(4).replace(".", ",") + ". " + difference + " " + rest,
          { tittel: words.confirm, ok: words.ok, avbryt: "Endre" },
        );
        problem = null;
        if (!ok) continue;
        const posted = await post(url, body);
        toast(words.posted + " er registrert (bilag " + posted.voucher + ")", true);
        load();
        return;
      } catch (e) {
        problem = e.message;
      }
    }
  }

  async function recordPayment() {
    if (inv.valuta) return recordCurrencyPayment();
    const words = settlementWords(inv);
    const open = kr(Math.abs(inv.remaining_ore));
    const choices = await moneyAccounts();
    const answer = await skjema(
      words.title,
      [
        { navn: "dato", etikett: "Betalt dato", type: "date", standard: today() },
        {
          navn: "belop",
          etikett: "Beløp (kr)",
          standard: open,
          hjelp: words.open + open + " kr. " + words.part,
        },
        {
          navn: "konto",
          etikett: words.account,
          type: "select",
          standard: defaultAccount(choices),
          valg: choices,
        },
      ],
      {
        ok: words.ok,
        melding: words.posted + " bokføres og avstemmes mot " + words.against + ". Den kan ikke slettes, bare tilbakeføres i Hovedbok.",
      },
    );
    if (!answer) return;
    let amount;
    try {
      amount = parseKr(answer.belop);
    } catch {
      toast("Skriv beløpet i kroner, f.eks. 1250 eller 99,50", false);
      return;
    }
    try {
      const posted = await post(base + words.url, {
        dato: answer.dato,
        belop_ore: amount,
        konto: answer.konto,
      });
      toast(words.posted + " er registrert (bilag " + posted.voucher + ")", true);
      load();
    } catch (e) {
      toast(e.message, false);
    }
  }

  async function writeOff() {
    const answer = await skjema(
      "Tapsfør faktura " + inv.invoice_no,
      [
        { navn: "dato", etikett: "Tapet er endelig konstatert", type: "date", standard: today() },
        {
          navn: "grunnlag",
          etikett: "Hvorfor tapet er endelig",
          type: "select",
          standard: inv.tapsgrunnlag[0].ground,
          valg: inv.tapsgrunnlag.map((g) => [g.ground, g.description]),
        },
        {
          navn: "notat",
          etikett: "Dokumentasjon",
          type: "textarea",
          hjelp: "Hva som viser at kravet er tapt, f.eks. melding fra inkassobyrå eller bostyrer. Dette er det du viser fram ved et bokettersyn.",
        },
      ],
      {
        ok: "Tapsfør " + kr(inv.remaining_ore) + " kr",
        farlig: true,
        melding:
          "Hele det utestående føres som tap, og mva-en av det føres til fradrag (mval. § 4-7). " +
          "Kravet mot nærstående kan bare tapsføres innen 24 måneder. Angres med tilbakeføring i Hovedbok.",
      },
    );
    if (!answer) return;
    try {
      const posted = await post(base + "/loss", answer);
      toast("Kravet er tapsført (bilag " + posted.voucher + ")", true);
      load();
    } catch (e) {
      toast(e.message, false);
    }
  }

  async function recover() {
    const answer = await skjema(
      "Innbetaling på tapsført faktura " + inv.invoice_no,
      [
        { navn: "dato", etikett: "Betalt dato", type: "date", standard: today() },
        {
          navn: "belop",
          etikett: "Beløp (kr)",
          standard: kr(lossLeft),
          hjelp: "Tapsført og ikke innbetalt: " + kr(lossLeft) + " kr.",
        },
      ],
      {
        ok: "Registrer innbetaling",
        melding: "Pengene føres på bank (1920), og tapet og mva-fradraget for beløpet tas tilbake i perioden de kom.",
      },
    );
    if (!answer) return;
    let amount;
    try {
      amount = parseKr(answer.belop);
    } catch {
      toast("Skriv beløpet i kroner, f.eks. 1250 eller 99,50", false);
      return;
    }
    try {
      const posted = await post(base + "/loss/recovery", { dato: answer.dato, belop_ore: amount });
      toast("Innbetalingen er registrert (bilag " + posted.voucher + ")", true);
      load();
    } catch (e) {
      toast(e.message, false);
    }
  }

  let sending = $state(false);

  $effect(() => {
    forgetInvoiceRoute(base);
  });

  async function startSend(options) {
    if (sending) return;
    sending = true;
    try {
      if (await sendInvoice(companyId, base, options)) load();
    } finally {
      sending = false;
    }
  }

  const send = () => startSend();
  const resend = () => startSend({ resend: true });

  function prepareSend() {
    if (harRett(companyId, "FAKTURA_SEND")) prepareInvoiceSend(companyId, base);
  }

  function pdf() {
    download(base + "/pdf", (inv.is_credit_note ? "kreditnota" : "faktura") + "-" + inv.invoice_no + ".pdf");
  }

  async function creditNote() {
    const ok = await bekreft(
      "Kreditnotaen opphever hele faktura " + inv.invoice_no + " (" + kr(inv.gross_ore) +
        "). Den bokføres og kan ikke angres.",
      { tittel: "Lag kreditnota", ok: "Lag kreditnota", farlig: true },
    );
    if (!ok) return;
    try {
      const credit = await post(base + "/credit-note", {});
      toast("Kreditnota " + credit.invoice_no + " er laget", true);
      location.hash = "#/c/" + companyId + "/faktura/" + credit.invoice_id;
    } catch (e) {
      toast(e.message, false);
    }
  }

  // Paid after the due date: the interest can still be claimed. The server
  // decides whether anything is owed (a credit note is not a late payment).
  let paidLate = $derived(
    inv?.status === "paid" &&
      inv.settlements.some((m) => m.date > inv.due_date) &&
      harRett(companyId, "PURRING_SKRIV"),
  );

  // Taken out of, or back into, the automatic reminders (#68).
  let automaticReminders = $derived(
    !!inv && inv.auto_reminders.active && !inv.is_credit_note && inv.remaining_ore > 0,
  );

  async function setPaused(paused) {
    let note = null;
    if (paused) {
      const answer = await skjema(
        "Unnta faktura " + inv.invoice_no + " fra automatisk purring",
        [{ navn: "notat", etikett: "Hvorfor", hjelp: "F.eks. at kunden bestrider kravet, eller en avtale om utsettelse." }],
        { ok: "Unnta fakturaen", melding: "Du kan fortsatt purre den selv, og ta den med igjen når som helst." },
      );
      if (!answer) return;
      note = answer.notat;
    }
    try {
      await post(base + "/reminders/pause", { paused, note });
      toast(paused ? "Fakturaen purres ikke automatisk" : "Fakturaen er med i automatisk purring igjen", true);
      load();
    } catch (e) {
      toast(e.message, false);
    }
  }

  async function repeat() {
    const answer = await skjema(
      "Gjenta faktura " + inv.invoice_no,
      [
        {
          navn: "intervall",
          etikett: "Hvor ofte",
          type: "select",
          standard: "manedlig",
          valg: [
            ["manedlig", "Hver måned"],
            ["kvartalsvis", "Hvert kvartal"],
            ["arlig", "Hvert år"],
          ],
        },
        { navn: "neste", etikett: "Første faktura lages", type: "date", standard: today() },
      ],
      { ok: "Gjenta fakturaen" },
    );
    if (!answer) return;
    try {
      await post("/companies/" + companyId + "/invoice-templates", {
        from_invoice_id: inv.invoice_id,
        intervall: answer.intervall,
        neste_dato: answer.neste,
      });
      toast("Fakturaen gjentas automatisk", true);
      location.hash = "#/c/" + companyId + "/faktura/repeterende";
    } catch (e) {
      toast(e.message, false);
    }
  }
</script>

<nav class="mb-3">
  <a class="link link-hover text-sm" href={"#/c/" + companyId + "/faktura"}>← Alle fakturaer</a>
</nav>

{#if error}
  <div class="alert alert-error" role="alert"><span>{error}</span></div>
{:else if !inv}
  <div class="flex justify-center p-12"><span class="loading loading-spinner loading-lg"></span></div>
{:else}
  <div class="flex flex-wrap items-center gap-3 mb-1">
    <h1 class="text-2xl font-bold">{title}</h1>
    <InvoiceStatus status={inv.status} dueDate={inv.due_date} />
  </div>
  <p class="opacity-70 mb-4">{inv.party_name}</p>

  <!-- Next step first, then every other action; wraps on a phone. -->
  <div class="card border border-base-300 bg-base-100 mb-6">
    <div class="card-body gap-3">
      <p>{next.text}</p>
      <div class="flex flex-wrap gap-2">
        {#if next.action === "send"}
          <button
            class="btn btn-primary"
            onclick={send}
            onpointerenter={prepareSend}
            onfocus={prepareSend}
            disabled={sending}
            aria-busy={sending}
          >
            {#if sending}<span class="loading loading-spinner loading-xs" aria-hidden="true"></span>{/if}
            Send til kunde
          </button>
        {:else if next.action === "reminder"}
          <button class="btn btn-primary" onclick={() => (showReminder = !showReminder)} aria-expanded={showReminder}>
            Purring
          </button>
        {:else if next.action === "payment"}
          <button class="btn btn-primary" onclick={recordPayment}>Registrer innbetaling</button>
        {:else if next.action === "refund"}
          <button class="btn btn-primary" onclick={recordPayment}>Registrer tilbakebetaling</button>
        {:else if next.action === "recovery"}
          <button class="btn btn-primary" onclick={recover}>Registrer innbetaling</button>
        {/if}
        {#if payable && next.action !== "payment"}
          <button class="btn" onclick={recordPayment}>Registrer innbetaling</button>
        {/if}
        {#if paidLate}
          <button class="btn" onclick={() => (showReminder = !showReminder)} aria-expanded={showReminder}>
            Krev forsinkelsesrente
          </button>
        {/if}
        <button class="btn" onclick={pdf}>Last ned PDF</button>
        {#if next.action !== "send"}
          <button
            class="btn"
            onclick={send}
            onpointerenter={prepareSend}
            onfocus={prepareSend}
            disabled={sending}
            aria-busy={sending}
          >
            {#if sending}<span class="loading loading-spinner loading-xs" aria-hidden="true"></span>{/if}
            {neverSent ? "Send til kunde" : "Send på nytt"}
          </button>
        {/if}
        <button
          class="btn btn-ghost"
          title="Elektronisk faktura (PEPPOL BIS Billing 3.0)"
          onclick={() => download(base + "/ehf", "ehf-" + inv.invoice_no + ".xml")}
        >
          EHF
        </button>
        {#if !inv.is_credit_note}
          <button class="btn btn-ghost" onclick={repeat}>Gjenta</button>
        {/if}
        {#if inv.status === "overdue" && next.action !== "reminder"}
          <button class="btn btn-ghost" onclick={() => (showReminder = !showReminder)} aria-expanded={showReminder}>
            Purring
          </button>
        {/if}
        {#if automaticReminders && !inv.auto_reminders.paused_note && harRett(companyId, "PURRING_SKRIV")}
          <button class="btn btn-ghost" onclick={() => setPaused(true)}>Unnta fra automatisk purring</button>
        {/if}
        {#if payable && !inv.valuta}
          <button class="btn btn-ghost sm:ml-auto" onclick={writeOff}>Tapsfør</button>
        {/if}
        {#if !inv.is_credit_note && inv.status !== "credited" && inv.status !== "written_off"}
          <button class="btn btn-ghost text-error {payable && !inv.valuta ? '' : 'sm:ml-auto'}" onclick={creditNote}>
            Lag kreditnota
          </button>
        {/if}
      </div>
      {#if automaticReminders && inv.auto_reminders.paused_note}
        <p class="text-sm">
          Unntatt fra automatisk purring: {inv.auto_reminders.paused_note}
          {#if harRett(companyId, "PURRING_SKRIV")}
            <button class="btn btn-xs ml-2" onclick={() => setPaused(false)}>Ta med igjen</button>
          {/if}
        </p>
      {/if}
      {#if showReminder}
        <PurringForm {companyId} invoiceId={inv.invoice_id} suggestedSteg={paidLate ? "rentekrav" : suggestedStep} onDone={load} />
      {/if}
    </div>
  </div>

  <div class="grid gap-6 lg:grid-cols-3">
    <div class="lg:col-span-2">
      <Card title="Linjer">
        <table class="table">
          <thead>
            <tr>
              <th scope="col">Beskrivelse</th>
              <th scope="col" class="text-right hidden sm:table-cell">Antall</th>
              <th scope="col" class="text-right hidden sm:table-cell">Pris</th>
              <th scope="col" class="text-right hidden sm:table-cell">Mva</th>
              <th scope="col" class="text-right">Beløp</th>
            </tr>
          </thead>
          <tbody>
            {#each inv.lines as l (l.line_no)}
              <tr>
                <td>
                  {l.description}
                  <span class="block text-sm opacity-70 sm:hidden">
                    {antallStr(l.quantity_milli)} × {kr(l.unit_price_ore)}{l.rabatt_bp
                      ? ", " + discountText(l.rabatt_bp) + " % rabatt"
                      : ""}
                  </span>
                  {#if l.prosjekt || l.avdeling}
                    <span class="block text-xs opacity-60">
                      {[l.prosjekt && "prosjekt " + l.prosjekt, l.avdeling && "avdeling " + l.avdeling].filter(Boolean).join(", ")}
                    </span>
                  {/if}
                </td>
                <td class="text-right tabular-nums hidden sm:table-cell">{antallStr(l.quantity_milli)}</td>
                <td class="text-right tabular-nums hidden sm:table-cell">
                  <span class="whitespace-nowrap">{kr(l.unit_price_ore)}</span>
                  {#if l.rabatt_bp}
                    <!-- The agreed discount (#94), under the price it reduces. -->
                    <span class="block text-xs opacity-70 whitespace-nowrap">−{discountText(l.rabatt_bp)} % rabatt</span>
                  {/if}
                </td>
                <td class="text-right tabular-nums hidden sm:table-cell whitespace-nowrap">{kr(l.vat_ore)}</td>
                <td class="text-right tabular-nums whitespace-nowrap">{kr(l.net_ore)}</td>
              </tr>
            {/each}
          </tbody>
          <tfoot>
            <tr>
              <th scope="row" colspan="4" class="text-right hidden sm:table-cell">Netto</th>
              <th scope="row" class="sm:hidden">Netto</th>
              <td class="text-right tabular-nums">{kr(inv.net_ore)}</td>
            </tr>
            <tr>
              <th scope="row" colspan="4" class="text-right hidden sm:table-cell">Mva</th>
              <th scope="row" class="sm:hidden">Mva</th>
              <td class="text-right tabular-nums">{kr(inv.vat_ore)}</td>
            </tr>
            <tr class="text-base">
              <th scope="row" colspan="4" class="text-right hidden sm:table-cell">Totalt{inv.valuta ? " (" + inv.valuta + ")" : ""}</th>
              <th scope="row" class="sm:hidden">Totalt</th>
              <td class="text-right tabular-nums font-bold">{kr(inv.net_ore + inv.vat_ore)}</td>
            </tr>
          </tfoot>
        </table>
      </Card>
    </div>

    <Card title="Detaljer">
      <dl class="grid grid-cols-[auto_1fr] gap-x-4 gap-y-2 text-sm">
        <dt class="opacity-70">Kunde</dt>
        <dd>{inv.party_name} <span class="opacity-60">({inv.party_no})</span></dd>
        {#if inv.buyer_reference}
          <dt class="opacity-70">Deres ref.</dt>
          <dd>{inv.buyer_reference}</dd>
        {/if}
        {#if inv.language === "en"}
          <dt class="opacity-70">Språk</dt>
          <dd>Engelsk</dd>
        {/if}
        <dt class="opacity-70">Fakturadato</dt>
        <dd>{formatDate(inv.invoice_date)}</dd>
        {#if !inv.is_credit_note}
          <dt class="opacity-70">Forfall</dt>
          <dd>{formatDate(inv.due_date)}</dd>
        {/if}
        {#if inv.delivery_date}
          <dt class="opacity-70">Levert</dt>
          <dd>{formatDate(inv.delivery_date)}{inv.delivery_place ? ", " + inv.delivery_place : ""}</dd>
        {/if}
        <dt class="opacity-70">Bokført</dt>
        <dd>
          <a class="link" href={"#/c/" + companyId + "/hovedbok/" + inv.voucher_id}>Bilag {inv.voucher}</a>
        </dd>
        <dt class="opacity-70">KID</dt>
        <dd class="font-mono">{inv.kid}</dd>
        <dt class="opacity-70">Utestående</dt>
        <dd class="tabular-nums">
          {#if inv.valuta}{kr(inv.remaining_valuta_cent)} {inv.valuta} ({kr(inv.remaining_ore)} kr){:else}{kr(inv.remaining_ore)}{/if}
        </dd>
        {#if inv.credits}
          <dt class="opacity-70">Krediterer</dt>
          <dd>
            <a class="link" href={"#/c/" + companyId + "/faktura/" + inv.credits.invoice_id}>
              Faktura {inv.credits.invoice_no}
            </a>
          </dd>
        {/if}
        {#if inv.credited_by}
          <dt class="opacity-70">Kreditert av</dt>
          <dd>
            <a class="link" href={"#/c/" + companyId + "/faktura/" + inv.credited_by.invoice_id}>
              Kreditnota {inv.credited_by.invoice_no}
            </a>
          </dd>
        {/if}
        <dt class="opacity-70">Sendt</dt>
        <dd>
          {#if sends === null}
            –
          {:else if sends.length === 0}
            Ikke sendt
          {:else}
            {#each sends as s (s.utsendelse_id)}
              <span class="block">
                {formatDate(s.sent_at)} til {s.to}
                {#if s.kanal === "peppol"}
                  {@const status = dispatchStatus(s.status)}
                  <span class="badge badge-soft badge-sm badge-{status.tone}">EHF: {status.text}</span>
                  {#if s.detalj}<span class="block text-sm opacity-70">{s.detalj}</span>{/if}
                  {#if s.kan_sendes_pa_nytt}
                    <button
                      class="btn btn-xs mt-1"
                      onclick={resend}
                      onpointerenter={prepareSend}
                      onfocus={prepareSend}
                      disabled={sending}
                    >
                      Send EHF på nytt
                    </button>
                  {/if}
                {/if}
              </span>
            {/each}
          {/if}
        </dd>
        <dt class="opacity-70">Laget av</dt>
        <dd>{inv.created_by}</dd>
      </dl>
    </Card>
  </div>

  {#if inv.tap.length}
    <Card title="Tap på krav">
      <ul class="grid gap-3">
        {#each inv.tap as t (t.voucher_id)}
          <li class:opacity-60={t.reversed}>
            <div class="flex flex-wrap gap-x-3">
              <span class="font-medium">{t.kind === "write_off" ? "Tapsført" : "Innbetalt etter tapsføring"}</span>
              <span class="tabular-nums">{kr(t.amount_ore)} kr</span>
              <span class="opacity-70">{formatDate(t.date)}</span>
              <a class="link" href={"#/c/" + companyId + "/hovedbok/" + t.voucher_id}>Bilag {t.voucher}</a>
              {#if t.reversed}<span class="badge badge-ghost badge-sm">Tilbakeført</span>{/if}
            </div>
            {#if t.ground_description}<p class="text-sm">{t.ground_description}</p>{/if}
            {#if t.note}<p class="text-sm opacity-70 whitespace-pre-line">{t.note}</p>{/if}
          </li>
        {/each}
      </ul>
    </Card>
  {/if}

  {#if inv.settlements.length}
    <Card title={inv.is_credit_note ? "Ført mot" : "Innbetalinger og kreditering"}>
      <table class="table">
        <caption class="sr-only">Det som har gjort opp fakturaen, med bilaget hver post er bokført på.</caption>
        <thead>
          <tr>
            <th scope="col">Dato</th>
            <th scope="col">Bilag</th>
            <th scope="col" class="hidden sm:table-cell">Tekst</th>
            <th scope="col" class="text-right">Beløp</th>
          </tr>
        </thead>
        <tbody>
          {#each inv.settlements as m, i (i)}
            <tr>
              <td class="whitespace-nowrap">{formatDate(m.date)}</td>
              <td class="whitespace-nowrap">
                <a class="link" href={"#/c/" + companyId + "/hovedbok/" + m.voucher_id}>{m.voucher}</a>
              </td>
              <td class="hidden sm:table-cell">{m.description}</td>
              <td class="text-right tabular-nums whitespace-nowrap">{kr(m.amount_ore)}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    </Card>
  {/if}
  <Traad {companyId} kind="invoice" anchorId={invoiceId} />
{/if}
