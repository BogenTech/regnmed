<script>
  // Hovedbok (docs/hovedbok.md): the book first — every voucher with its
  // lines — and each voucher on its own page (#/c/{id}/hovedbok/{uuid}),
  // where it is reversed or given its missing document. «Kjøp og salg»
  // posts a purchase or income asked in business words (#98). Manual posting,
  // the chart of accounts, accruals and the daily cash settlement each
  // have their own tab and address. A four-digit `extra` is an account's
  // postings for a year. Period locking is here as well as under
  // Administrasjon: the accountant locks every month (#419). «Privat» is
  // for a sole proprietor only (#97).
  import VoucherList from "./VoucherList.svelte";
  import VoucherPage from "./VoucherPage.svelte";
  import NewVoucher from "./NewVoucher.svelte";
  import Registrer from "./Registrer.svelte";
  import ChartOfAccounts from "./ChartOfAccounts.svelte";
  import AccountDetail from "./AccountDetail.svelte";
  import Accruals from "./Accruals.svelte";
  import Kassaoppgjor from "./Kassaoppgjor.svelte";
  import Private from "./Private.svelte";
  import Periode from "../periode/Periode.svelte";
  import { isEnk } from "../../lib/me.svelte.js";

  let { companyId, extra, query = "" } = $props();

  let TABS = $derived([
    ["", "Bilag"],
    ["registrer", "Kjøp og salg"],
    ["ny", "Nytt bilag"],
    ...(isEnk(companyId) ? [["privat", "Privat"]] : []),
    ["kontoplan", "Kontoplan"],
    ["periodisering", "Periodisering"],
    ["kasse", "Kassaoppgjør"],
    ["periode", "Periodelås"],
  ]);
  const isId = (s) => /^[0-9a-f]{8}-[0-9a-f-]{27}$/i.test(s || "");
  const isAccount = (s) => /^\d{4}$/.test(s || "");
  let tab = $derived(TABS.some(([k]) => k === (extra || "")) ? extra || "" : null);
</script>

{#if isId(extra)}
  {#key companyId + extra}<VoucherPage {companyId} voucherId={extra} />{/key}
{:else if isAccount(extra)}
  {#key companyId + extra}<AccountDetail {companyId} account={extra} {query} />{/key}
{:else}
  <h1 class="text-2xl font-bold mb-4">Hovedbok</h1>
  {#if tab === null}
    <div class="alert alert-warning"><span>Ukjent side «{extra}».</span></div>
  {:else}
    <nav class="tabs tabs-box mb-4 w-fit max-w-full overflow-x-auto flex-nowrap" aria-label="Hovedbok">
      {#each TABS as [key, label] (key)}
        <a
          class="tab whitespace-nowrap {tab === key ? 'tab-active' : ''}"
          href={"#/c/" + companyId + "/hovedbok" + (key ? "/" + key : "")}
          aria-current={tab === key ? "page" : undefined}
        >
          {label}
        </a>
      {/each}
    </nav>
    {#key companyId + tab}
      {#if tab === ""}
        <VoucherList {companyId} {query} />
      {:else if tab === "registrer"}
        <Registrer {companyId} />
      {:else if tab === "ny"}
        <NewVoucher {companyId} />
      {:else if tab === "privat"}
        <Private {companyId} />
      {:else if tab === "kontoplan"}
        <ChartOfAccounts {companyId} />
      {:else if tab === "periodisering"}
        <Accruals {companyId} />
      {:else if tab === "periode"}
        <Periode {companyId} />
      {:else}
        <Kassaoppgjor {companyId} />
      {/if}
    {/key}
  {/if}
{/if}
