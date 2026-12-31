<script>
  // An ordre becomes an invoice, all of it or what was delivered now. The
  // fields start at everything that is left, so an ordre delivered at once
  // needs no typing. Lands on the new invoice, where sending it is next.
  import { onMount, untrack } from "svelte";
  import { post } from "../../lib/api.js";
  import { kr, antallStr, parseAntall, today } from "../../lib/format.js";
  import { toast } from "../../lib/toast.svelte.js";
  import { bekreft } from "../../lib/dialog.svelte.js";
  import { lineNetOre, discountOre } from "./invoiceMath.js";

  // `order`: a row of the ordre list with its `lines`.
  let { companyId, order, onCancel } = $props();

  let lines = $state(
    untrack(() =>
      order.lines
        .map((l) => ({ ...l, left: l.quantity_milli - l.invoiced_milli }))
        .filter((l) => l.left)
        .map((l) => ({ ...l, now: antallStr(l.left) })),
    ),
  );
  let deliveryDate = $state(today());
  let busy = $state(false);
  let form = $state();
  onMount(() => form.querySelector("input")?.focus());

  // Thousandths, or null when it is not a quantity between 0 and what is left.
  function quantity(l) {
    let q;
    try {
      q = parseAntall(l.now);
    } catch {
      return null;
    }
    return q === 0 || (Math.sign(q) === Math.sign(l.left) && Math.abs(q) <= Math.abs(l.left)) ? q : null;
  }
  const net = (l) => {
    const before = lineNetOre(quantity(l) ?? 0, l.unit_price_ore);
    return before - discountOre(before, l.rabatt_bp);
  };
  let total = $derived(lines.reduce((sum, l) => sum + net(l), 0));
  let all = $derived(lines.every((l) => quantity(l) === l.left));

  async function issue() {
    const wrong = lines.find((l) => quantity(l) === null);
    if (wrong) return toast(wrong.description + ": skriv et antall fra 0 til " + antallStr(wrong.left), false);
    const parts = lines.map((l) => ({ line_no: l.line_no, quantity_milli: quantity(l) })).filter((p) => p.quantity_milli);
    if (!parts.length) return toast("Skriv hva som er levert på minst én linje", false);
    if (!deliveryDate) return toast("Velg leveringsdato", false);
    const ok = await bekreft(
      "Faktura til " + order.party_name + " for " + (all ? "" : "en del av ") + "ordre O-" + order.doc_no + ", " +
        kr(total) + " kr pluss mva. En utstedt faktura kan ikke endres. Feil rettes med kreditnota.",
      { tittel: "Utstede fakturaen?", ok: "Utsted faktura" },
    );
    if (!ok) return;
    busy = true;
    try {
      const issued = await post("/companies/" + companyId + "/orders/" + order.id + "/invoice", {
        leveringsdato: deliveryDate,
        lines: parts,
      });
      toast("Faktura " + issued.invoice_no + " er utstedt", true);
      location.hash = "#/c/" + companyId + "/faktura/" + issued.invoice_id;
    } catch (error) {
      toast(error.message, false);
    }
    busy = false;
  }
</script>

<form
  class="border border-base-300 rounded-box p-4 mb-4"
  novalidate
  bind:this={form}
  onsubmit={(e) => {
    e.preventDefault();
    issue();
  }}
>
  <h3 class="font-semibold">Fakturer ordre O-{order.doc_no} til {order.party_name}</h3>
  <p class="text-sm opacity-70 mb-3">
    Har du levert bare noe, skriver du hvor mye. Resten blir stående på ordren til neste faktura.
  </p>
  {#each lines as line (line.line_no)}
    <div class="flex flex-wrap items-center gap-x-3 gap-y-1 border-b border-base-200 py-2">
      <label class="contents">
        <span class="basis-full sm:basis-0 sm:grow">{line.description}</span>
        <input class="input input-sm w-24 text-right" inputmode="decimal" bind:value={line.now} />
        <span class="text-sm opacity-70 sm:w-24">
          av {antallStr(line.left)}{line.invoiced_milli ? " igjen" : ""}
        </span>
      </label>
      <output class="ml-auto sm:ml-0 sm:w-28 text-right tabular-nums text-sm">{quantity(line) === null ? "" : kr(net(line))}</output>
    </div>
  {/each}
  <div class="flex flex-wrap items-end gap-3 mt-3">
    <label class="flex flex-col gap-1 text-sm">
      Leveringsdato
      <input type="date" class="input input-sm" bind:value={deliveryDate} />
    </label>
    <span class="ml-auto text-sm" aria-live="polite">Netto <b class="tabular-nums">{kr(total)}</b> pluss mva</span>
  </div>
  <div class="flex gap-2 mt-3">
    <button class="btn btn-sm btn-primary" disabled={busy}>Utsted faktura</button>
    <button type="button" class="btn btn-sm btn-ghost" onclick={onCancel}>Avbryt</button>
  </div>
</form>
