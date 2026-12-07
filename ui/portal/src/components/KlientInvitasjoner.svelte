<script>
  // A firm wants an oppdrag for a company and invited this address
  // (#419 F1). Unlike member invitations it is NOT redeemed by itself:
  // accepting creates the company (with this person as admin) and gives
  // the firm an oppdrag, so it has to be a choice.
  import { post } from "../lib/api.js";
  import { toast } from "../lib/toast.svelte.js";
  import { bekreft } from "../lib/dialog.svelte.js";
  import { loadMe, me } from "../lib/me.svelte.js";
  import { OMFANG, omfangNavn, tjeneste } from "../sections/oppdrag/byra.js";

  let opptatt = $state(false);

  async function godta(i) {
    opptatt = true;
    try {
      const svar = await post("/client-invitations/" + i.id + "/accept", {});
      toast(i.byra + " har nå oppdrag for " + i.navn, true);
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
      <h2 class="card-title">
        {i.byra} vil {tjeneste(i.role)} for {i.navn}
      </h2>
      <p class="text-sm opacity-70">Org.nr. {i.orgnr}</p>
      <p class="text-sm">
        Byrået får: <strong>{omfangNavn(i.role)}</strong>{#if OMFANG.find((o) => o.role === i.role)}
          — {OMFANG.find((o) => o.role === i.role).hjelp.toLowerCase()}{/if}.
      </p>
      {#if i.melding}<blockquote class="border-l-4 border-base-300 pl-3 text-sm whitespace-pre-line">{i.melding}</blockquote>{/if}
      <p class="text-sm">
        {#if i.selskap_finnes}
          Selskapet er allerede i regnmed. Godtar du, får byrået et oppdrag hos selskapet.
        {:else}
          Godtar du, opprettes {i.navn} i regnmed med opplysninger fra Enhetsregisteret, du blir
          administrator, og byrået får et oppdrag.
        {/if}
        Du kan avslutte oppdraget når som helst under Administrasjon → Oppdrag og integrasjoner.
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
