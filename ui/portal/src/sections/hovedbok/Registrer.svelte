<script>
  // «Kjøp og salg» (#98, docs/hovedbok.md): a purchase or an income
  // registered in business words — what it was, what it cost, how it
  // was paid — by someone who does not know the chart of accounts. The
  // kinds come from the server (regnmed-core::voucher_kinds) with
  // /accounts; the lines that will be posted are always shown, and the
  // account and VAT can be changed. It posts through the same
  // POST /vouchers as Nytt bilag, so attestation and period locks apply,
  // and lands on the voucher, where the receipt is attached.
  import { api, post } from "../../lib/api.js";
  import { kr, oreOrNull, today } from "../../lib/format.js";
  import { harRett, isEnk } from "../../lib/me.svelte.js";
  import { toast } from "../../lib/toast.svelte.js";
  import KontoVelger from "../../components/KontoVelger.svelte";
  import LoadError from "../../components/LoadError.svelte";
  import { PAYMENT, splitGross } from "../bilag/bookingMath.js";
  import { VAT } from "./voucherMath.js";
  import { registeredOn } from "./privateMath.js";
  import { INCOME_VAT, PURCHASE_VAT, purchaseAccount, wizardLines } from "./wizardMath.js";

  let { companyId } = $props();

  const base = $derived("/companies/" + companyId);
  const RECEIVED = { bank: PAYMENT.bank.account, kontant: PAYMENT.kontant.account };

  let data = $state(null); // { kontoer, standard, veiviser, suppliers, registrations }
  let loadError = $state(null);
  let income = $state(false);
  let slug = $state("");
  let date = $state(today());
  let gross = $state("");
  let vatCode = $state("");
  let account = $state("");
  let payment = $state("bank");
  let supplierNo = $state("");
  let lastAccount = $state(null);
  let lasting = $state(""); // "ja" | "nei" | ""
  let description = $state("");
  let submitted = $state(false);
  let busy = $state(false);

  function load() {
    loadError = null;
    Promise.all([
      api(base + "/accounts"),
      api(base + "/parties?kind=leverandor").catch(() => ({ parties: [] })),
      api(base + "/settings").catch(() => ({})),
    ])
      .then(([a, p, s]) => {
        data = {
          kontoer: a.kontoer || [],
          standard: a.standard || [],
          veiviser: a.veiviser,
          suppliers: p.parties || [],
          registrations: s.registrering_historikk,
        };
      })
      .catch((e) => (loadError = e.message));
  }
  $effect(load);

  let kinds = $derived((income ? data?.veiviser.inntekt : data?.veiviser.kjop) || []);
  let kind = $derived(kinds.find((k) => k.type === slug));
  let registered = $derived(registeredOn(data?.registrations, date));
  let effectiveVat = $derived(registered ? vatCode : "");
  let grossOre = $derived(gross.trim() ? oreOrNull(gross) : null);
  let netOre = $derived(grossOre > 0 ? splitGross(grossOre, VAT[effectiveVat]?.bp ?? 0).base : 0);
  let limit = $derived(data?.veiviser.aktiveringsgrense_ore);
  let assetQuestion = $derived(!income && !!kind?.anleggskonto && limit != null && netOre >= limit);
  let postedAccount = $derived(
    assetQuestion && account === kind.konto ? purchaseAccount(kind, netOre, lasting === "ja", limit) : account.trim(),
  );
  let moneyAccount = $derived(income ? RECEIVED[payment] : PAYMENT[payment]?.account);
  let payments = $derived(
    income
      ? [
          ["bank", "Til bankkontoen"],
          ["kontant", "Kontant"],
        ]
      : Object.entries(PAYMENT)
          .filter(([, p]) => !p.enk || isEnk(companyId))
          .map(([key, p]) => [key, p.label.replace("Faktura som skal betales", "Faktura, betales senere")]),
  );
  let lines = $derived(
    grossOre > 0 && postedAccount && moneyAccount
      ? wizardLines({
          income,
          grossOre,
          vatCode: effectiveVat,
          account: postedAccount,
          moneyAccount,
          partyNo: !income && payment === "faktura" ? supplierNo : null,
        })
      : [],
  );
  const nameOf = (nr) => [...(data?.kontoer || []), ...(data?.standard || [])].find((k) => k.number === nr)?.name || "";
  const known = (nr) => data.kontoer.some((k) => k.number === nr && k.active) || data.standard.some((s) => s.number === nr);

  let problem = $derived(
    !kind
      ? income
        ? "Velg hva du fikk betalt for"
        : "Velg hva du kjøpte"
      : !grossOre || grossOre <= 0
        ? "Skriv beløpet inkl. mva"
        : !account.trim()
          ? "Velg konto"
          : !known(postedAccount)
            ? "Konto " + postedAccount + " finnes ikke eller er deaktivert. Se Kontoplan."
            : !income && payment === "faktura" && !supplierNo
              ? "Velg leverandøren"
              : assetQuestion && !lasting
                ? "Svar på om det skal brukes i tre år eller mer"
                : !description.trim()
                  ? "Skriv hva bilaget gjelder"
                  : null,
  );

  function switchTo(toIncome) {
    income = toIncome;
    slug = "";
    payment = "bank";
    supplierNo = "";
    lastAccount = null;
  }

  function pick(k) {
    slug = k.type;
    account = lastAccount && !income ? lastAccount : k.konto;
    vatCode = k.vat_code || "";
    lasting = "";
    if (!description.trim() || kinds.some((o) => o.navn === description)) description = k.navn;
  }

  async function pickSupplier() {
    lastAccount = null;
    const s = data.suppliers.find((p) => p.party_no === supplierNo);
    if (!s) return;
    try {
      lastAccount = (await api(base + "/parties/" + s.party_id)).siste_konto || null;
      if (lastAccount && kind) account = lastAccount;
    } catch {}
    if (!description.trim() || kinds.some((o) => o.navn === description)) description = (kind?.navn || "Kjøp") + ", " + s.name;
  }

  async function submit(event) {
    event.preventDefault();
    submitted = true;
    if (problem || busy) return;
    busy = true;
    try {
      for (const nr of new Set(lines.map((l) => l.account))) {
        // A standard account joins the chart on first use; anything else is named by the server.
        if (!data.kontoer.some((k) => k.number === nr) && data.standard.some((k) => k.number === nr))
          await post(base + "/accounts", { number: nr });
      }
      const r = await post(base + "/vouchers", {
        journal_code: "GL",
        date,
        description: description.trim(),
        lines,
      });
      toast("Bokført som bilag " + r.voucher + (postedAccount === kind.anleggskonto ? ". Registrer driftsmidlet under Anlegg." : ""), true);
      location.hash = "#/c/" + companyId + "/hovedbok/" + r.voucher_id;
    } catch (e) {
      toast(e.message, false);
      busy = false;
    }
  }
</script>

{#if loadError}
  <LoadError error={loadError} retry={load} />
{:else if !data}
  <span class="loading loading-dots loading-sm" aria-label="Laster"></span>
{:else if !harRett(companyId, "BILAG_BOKFOR")}
  <div class="alert alert-info alert-soft text-sm"><span>Du har ikke tilgang til å bokføre.</span></div>
{:else}
  <form class="card border border-base-300 bg-base-100 max-w-4xl" novalidate onsubmit={submit}>
    <div class="card-body gap-4">
      <p class="text-sm opacity-70">
        Registrer et kjøp eller en inntekt uten å kunne kontoplanen. Har du kvitteringen som fil, er
        <a class="link" href={"#/c/" + companyId + "/bilag"}>Bilag</a> raskere: last den opp der. Her legger du den ved bilaget etterpå.
      </p>

      <div role="radiogroup" aria-label="Hva vil du registrere" class="join">
        <button type="button" role="radio" aria-checked={!income} class="btn join-item {!income ? 'btn-primary' : ''}" onclick={() => switchTo(false)}>
          Kjøp
        </button>
        <button type="button" role="radio" aria-checked={income} class="btn join-item {income ? 'btn-primary' : ''}" onclick={() => switchTo(true)}>
          Inntekt
        </button>
      </div>

      <fieldset class="fieldset">
        <legend class="fieldset-legend">{income ? "Hva fikk du betalt for?" : "Hva kjøpte du?"}</legend>
        <div class="grid gap-2 sm:grid-cols-2 lg:grid-cols-3">
          {#each kinds as k (k.type)}
            <label class="label cursor-pointer items-start gap-2 border rounded-box px-3 py-2 whitespace-normal {slug === k.type ? 'border-primary' : 'border-base-300'}">
              <input type="radio" class="radio radio-sm mt-0.5" name="kind" checked={slug === k.type} onchange={() => pick(k)} />
              <span>
                <span class="block text-base-content text-sm font-medium">{k.navn}</span>
                <span class="block text-xs">{k.hjelp}</span>
              </span>
            </label>
          {/each}
        </div>
        {#if income}
          <span class="label whitespace-normal">
            Sender du faktura til kunden, lag den under <a class="link" href={"#/c/" + companyId + "/faktura"}>Faktura</a> i stedet.
          </span>
        {/if}
      </fieldset>

      {#if kind}
        <fieldset class="fieldset">
          <legend class="fieldset-legend">{income ? "Hvor kom pengene?" : "Hvordan ble det betalt?"}</legend>
          <div class="flex flex-wrap gap-2">
            {#each payments as [key, label] (key)}
              <label class="label cursor-pointer gap-2 border rounded-box px-3 py-2 {payment === key ? 'border-primary' : 'border-base-300'}">
                <input type="radio" class="radio radio-sm" name="payment" value={key} bind:group={payment} />
                <span class="text-sm text-base-content">{label}</span>
              </label>
            {/each}
          </div>
          {#if !income && !isEnk(companyId)}
            <span class="label whitespace-normal">
              Betalt med egne penger? Det er et utlegg: registrer det under <a class="link" href={"#/c/" + companyId + "/utlegg"}>Utlegg</a>.
            </span>
          {/if}
        </fieldset>

        <div class="grid gap-3 sm:grid-cols-2">
          {#if !income && payment === "faktura"}
            <label class="fieldset sm:col-span-2">
              <span class="fieldset-legend">Leverandør</span>
              <select class="select w-full" bind:value={supplierNo} onchange={pickSupplier}>
                <option value="">Velg leverandør</option>
                {#each data.suppliers as s (s.party_no)}
                  <option value={s.party_no}>{s.name}</option>
                {/each}
              </select>
              <span class="label whitespace-normal">
                {#if lastAccount}
                  Sist bokført på {lastAccount} {nameOf(lastAccount)}, foreslått under.
                {:else}
                  Mangler den? <a class="link" href={"#/c/" + companyId + "/leverandorer/ny"}>Legg til leverandør</a>.
                {/if}
              </span>
            </label>
          {/if}
          <label class="fieldset">
            <span class="fieldset-legend">Dato</span>
            <input type="date" class="input w-full" bind:value={date} />
          </label>
          <label class="fieldset">
            <span class="fieldset-legend">Beløp inkl. mva (kr)</span>
            <input class="input w-full text-right" inputmode="decimal" autocomplete="off" bind:value={gross} />
          </label>
          <label class="fieldset">
            <span class="fieldset-legend">Mva</span>
            {#if registered}
              <select class="select w-full" bind:value={vatCode}>
                {#each income ? INCOME_VAT : PURCHASE_VAT as [code, label] (code)}
                  <option value={code}>{label}</option>
                {/each}
              </select>
            {:else}
              <input class="input w-full" disabled value="Ikke mva-registrert" />
            {/if}
          </label>
          <div class="fieldset py-0">
            <label class="fieldset-legend" for="reg-konto">Konto (foreslått)</label>
            <KontoVelger id="reg-konto" kontoer={data.kontoer} standard={data.standard} bind:value={account} cls="input w-full" />
          </div>
          {#if assetQuestion}
            <fieldset class="fieldset sm:col-span-2">
              <legend class="fieldset-legend">Skal det brukes i tre år eller mer?</legend>
              <div class="flex gap-4">
                <label class="label cursor-pointer gap-2"><input type="radio" class="radio radio-sm" name="lasting" value="ja" bind:group={lasting} /> Ja</label>
                <label class="label cursor-pointer gap-2"><input type="radio" class="radio radio-sm" name="lasting" value="nei" bind:group={lasting} /> Nei</label>
              </div>
              <span class="label whitespace-normal">
                Det kostet minst {kr(limit)} kr uten mva. Varer det i tre år eller mer, er det et driftsmiddel: det føres som en eiendel og
                avskrives under Anlegg, ikke som en kostnad nå.
              </span>
            </fieldset>
          {/if}
          <label class="fieldset sm:col-span-2">
            <span class="fieldset-legend">Tekst på bilaget</span>
            <input class="input w-full" bind:value={description} />
          </label>
        </div>

        {#if lines.length}
          <div class="overflow-x-auto">
            <table class="table table-sm">
              <caption class="text-left text-sm opacity-70 pb-1">Dette bokføres</caption>
              <thead><tr><th scope="col">Konto</th><th scope="col" class="text-right">Debet</th><th scope="col" class="text-right">Kredit</th></tr></thead>
              <tbody>
                {#each lines as l, i (i)}
                  <tr>
                    <td><span class="font-mono">{l.account}</span> {nameOf(l.account)}{l.vat_code ? " · mva-kode " + l.vat_code : ""}</td>
                    <td class="text-right tabular-nums">{l.amount_ore > 0 ? kr(l.amount_ore) : ""}</td>
                    <td class="text-right tabular-nums">{l.amount_ore < 0 ? kr(-l.amount_ore) : ""}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        {/if}
      {/if}

      <div class="flex flex-wrap items-center gap-3">
        <button class="btn btn-primary" type="submit" disabled={busy}>
          {#if busy}<span class="loading loading-spinner loading-sm"></span>{/if}
          Bokfør
        </button>
        {#if submitted && problem}
          <p class="text-error text-sm" role="alert">{problem}</p>
        {/if}
      </div>
    </div>
  </form>
{/if}
