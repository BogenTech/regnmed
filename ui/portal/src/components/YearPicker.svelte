<script>
  // A year stepper with names a screen reader can say. Another year is
  // another page to what is being written, so unsaved input asks first.
  import { kanForlate } from "../lib/ulagret.js";

  let { year = $bindable() } = $props();

  async function step(by) {
    if (await kanForlate()) year += by;
  }
</script>

<div class="join" role="group" aria-label="År">
  <button class="btn btn-sm join-item" aria-label={"Forrige år, " + (year - 1)} onclick={() => step(-1)}>‹</button>
  <span class="btn btn-sm join-item pointer-events-none tabular-nums" aria-live="polite">{year}</span>
  <button class="btn btn-sm join-item" aria-label={"Neste år, " + (year + 1)} onclick={() => step(1)}>›</button>
</div>
