<script>
  // Antall meldinger på et anker i en liste (#96). Uthevet når noe er
  // ulest, så et ubesvart spørsmål synes i innboksen.
  import Ikon from "./Ikon.svelte";
  import { prefs } from "../lib/prefs.svelte.js";

  let { t } = $props();
</script>

{#if t}
  <span
    class="badge badge-sm gap-1 ml-1 align-middle {t.uleste ? 'badge-primary' : 'badge-ghost'}"
    title={t.meldinger + (t.meldinger === 1 ? " melding" : " meldinger") + (t.uleste ? ", " + t.uleste + " ulest" : "")}
  >
    <Ikon navn="meldinger" stil={prefs.ikonstil === "ingen" ? "linje" : null} />
    <span aria-hidden="true">{t.meldinger}</span>
    <span class="sr-only">{t.meldinger} meldinger{t.uleste ? ", " + t.uleste + " ulest" : ""}</span>
  </span>
{/if}
