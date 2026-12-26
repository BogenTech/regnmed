<script>
  // Support access while it is open (docs/auth.md §8): the customer's admins
  // see who is in, and BogenTech's own see that they are in as support.
  import { formatTime } from "../lib/format.js";

  let { company } = $props();

  function kan(a) {
    if (a.changes) return a.payroll ? "lese, endre og se lønn" : "lese og endre, uten lønn";
    return a.payroll ? "lese, også lønn" : "lese, uten lønn";
  }
</script>

{#if company?.access === "support"}
  <div class="alert alert-warning mb-4 text-sm" role="status">
    <span>
      Du er inne som BogenTech støtte til {formatTime(company.expires_at)}, og kan {kan(company)}.
      Alt du gjør, blir logget og vist til kunden.
      <a class="link" href="#/plattform">Til plattformen</a>
    </span>
  </div>
{/if}
{#each company?.support ?? [] as a (a.id)}
  <div class="alert alert-warning mb-4 text-sm" role="status">
    <span>
      {a.person} i BogenTech har støttetilgang til {formatTime(a.expires_at)}, og kan {kan(a)}.
      <a class="link" href={"#/c/" + company.company_id + "/admin/brukere"}>
        Se hva som blir gjort, eller avslutt
      </a>
    </span>
  </div>
{/each}
