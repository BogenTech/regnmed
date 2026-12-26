<script>
  // Tells BogenTech's own staff that they are in a company as support
  // (docs/auth.md §8). The customer reads the log under Brukere og roller.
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
