<script>
  // Et byrå vil føre regnskapet for et selskap, og har invitert denne
  // e-postadressen (#419 F1). Invitasjonen løses IKKE inn av seg selv
  // slik medlemsinvitasjoner gjør: å godta oppretter selskapet (med deg
  // som administrator) og gir byrået et oppdrag — det skal være et valg.
  import { post } from "../lib/api.js";
  import { toast } from "../lib/toast.svelte.js";
  import { bekreft } from "../lib/dialog.svelte.js";
  import { loadMe, me } from "../lib/me.svelte.js";

  let opptatt = $state(false);

  async function godta(i) {
    opptatt = true;
    try {
      const svar = await post("/client-invitations/" + i.id + "/accept", {});
      toast(i.byra + " fører nå regnskapet for " + i.navn, true);
      await loadMe(true);
      location.hash = "#/c/" + svar.company_id + "/oversikt";
    } catch (error) {
      toast(error.message, false);
      await loadMe(true);
    } finally {
      opptatt = false;
    }
  }

  async function avsla(i) {
    const ok = await bekreft("Avslå invitasjonen fra " + i.byra + "? Byrået får beskjed om at du sa nei.", {
      tittel: "Avslå invitasjon",
      ok: "Avslå",
      farlig: true,
    });
    if (!ok) return;
    opptatt = true;
    try {
      await post("/client-invitations/" + i.id + "/decline", {});
      toast("Invitasjonen er avslått", true);
    } catch (error) {
      toast(error.message, false);
    } finally {
      opptatt = false;
      await loadMe(true);
    }
  }
</script>

{#each me.klientinvitasjoner as i (i.id)}
  <div class="card border border-primary bg-base-100 mb-4">
    <div class="card-body">
      <h2 class="card-title">{i.byra} vil føre regnskapet for {i.navn}</h2>
      <p class="text-sm opacity-70">Org.nr. {i.orgnr}</p>
      {#if i.melding}<blockquote class="border-l-4 border-base-300 pl-3 text-sm whitespace-pre-line">{i.melding}</blockquote>{/if}
      <p class="text-sm">
        {#if i.selskap_finnes}
          Selskapet er allerede i regnmed. Godtar du, får byrået et oppdrag hos selskapet.
        {:else}
          Godtar du, opprettes {i.navn} i regnmed med opplysninger fra Enhetsregisteret, du blir
          administrator, og byrået får et oppdrag.
        {/if}
        Du kan avslutte oppdraget når som helst under Administrasjon → Oppdrag.
      </p>
      <div class="card-actions justify-end">
        <button class="btn btn-sm btn-outline" disabled={opptatt} onclick={() => avsla(i)}>Avslå</button>
        <button class="btn btn-sm btn-primary" disabled={opptatt} onclick={() => godta(i)}>
          {#if opptatt}<span class="loading loading-spinner loading-xs"></span>{/if}
          Godta
        </button>
      </div>
    </div>
  </div>
{/each}
