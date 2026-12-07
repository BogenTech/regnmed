<script>
  // The firm invites its own clients (#419 F1). The firm starts it, but
  // only the owner of the address can finish it: nothing is created until
  // they log in and accept, and then THEY administer the company — the
  // firm only gets an oppdrag the company can end.
  import { api, post } from "../../lib/api.js";
  import { formatTime } from "../../lib/format.js";
  import { toast } from "../../lib/toast.svelte.js";
  import { bekreft } from "../../lib/dialog.svelte.js";
  import Card from "../../components/Card.svelte";
  import { OMFANG, omfangNavn } from "../oppdrag/byra.js";

  let { firmId, kind, admin, invitasjoner, onDone } = $props();

  const STATUS = {
    open: ["Venter på svar", "badge-warning"],
    accepted: ["Godtatt", "badge-success"],
    declined: ["Avslått", "badge-error"],
    revoked: ["Trukket tilbake", "badge-ghost"],
  };

  let orgnr = $state("");
  let epost = $state("");
  let melding = $state("");
  // What the oppdrag will cover (#419); a revisjon has no choice.
  let omfang = $state("bokforing");
  let enhet = $state(null);
  let opptatt = $state(false);

  // Enhetsregisteret's name before sending, so a mistyped orgnr does
  // not invite the wrong company. A failed lookup is only a hint: the
  // server checks the register again on send.
  $effect(() => {
    const nr = orgnr.replace(/\s/g, "");
    enhet = null;
    if (!/^\d{9}$/.test(nr)) return;
    api("/registry/enheter/" + nr + "?authorisations=false")
      .then((svar) => {
        if (orgnr.replace(/\s/g, "") === nr) enhet = svar;
      })
      .catch(() => {
        if (orgnr.replace(/\s/g, "") === nr) enhet = { feil: true };
      });
  });

  async function inviter(event) {
    event.preventDefault();
    if (opptatt) return;
    opptatt = true;
    try {
      const svar = await post("/firms/" + firmId + "/client-invitations", {
        orgnr: orgnr.replace(/\s/g, ""),
        epost: epost.trim(),
        role: kind === "regnskap" ? omfang : null,
        melding: melding.trim() || null,
      });
      toast(
        svar.epost_sendt
          ? "Invitasjonen til " + svar.navn + " er sendt til " + epost.trim()
          : "Invitasjonen er registrert, men e-posten gikk ikke ut. Si fra til kunden selv.",
        svar.epost_sendt,
      );
      orgnr = "";
      epost = "";
      melding = "";
      omfang = "bokforing";
      onDone();
    } catch (error) {
      toast(error.message, false);
    } finally {
      opptatt = false;
    }
  }

  async function utfor(sti, melding) {
    opptatt = true;
    try {
      await post("/firms/" + firmId + "/client-invitations/" + sti, {});
      toast(melding, true);
    } catch (error) {
      toast(error.message, false);
    } finally {
      opptatt = false;
      onDone();
    }
  }

  async function trekk(i) {
    const ok = await bekreft("Trekke tilbake invitasjonen til " + i.navn + "? Lenken i e-posten slutter å virke.", {
      tittel: "Trekk tilbake",
      ok: "Trekk tilbake",
      farlig: true,
    });
    if (ok) await utfor(i.id + "/revoke", "Invitasjonen er trukket tilbake");
  }
</script>

<Card title="Inviter klienter">
  <p class="text-sm opacity-70 mb-3">
    Skriv kundens organisasjonsnummer og e-postadressen til daglig leder eller styreleder. Ingenting
    opprettes før vedkommende logger inn og godtar — da blir kunden administrator for selskapet, og
    dere får oppdraget.
  </p>

  {#if admin}
    <form class="grid gap-2 sm:grid-cols-2 mb-3" onsubmit={inviter}>
      <label class="fieldset py-0">
        <span class="fieldset-legend">Organisasjonsnummer</span>
        <input
          class="input input-sm w-full"
          inputmode="numeric"
          autocomplete="off"
          required
          placeholder="9 siffer"
          bind:value={orgnr}
        />
        <span class="text-xs min-h-4" aria-live="polite">
          {#if enhet?.feil}
            <span class="text-warning">Fant ikke enheten i Enhetsregisteret, eller oppslaget feilet</span>
          {:else if enhet}
            {enhet.navn}{enhet.slettet ? " — slettet" : enhet.konkurs ? " — konkurs" : ""}
          {/if}
        </span>
      </label>
      <label class="fieldset py-0">
        <span class="fieldset-legend">Kundens e-postadresse</span>
        <input
          class="input input-sm w-full"
          type="email"
          autocomplete="off"
          required
          placeholder="dagligleder@kunde.no"
          bind:value={epost}
        />
      </label>
      {#if kind === "regnskap"}
        <label class="fieldset py-0 sm:col-span-2">
          <span class="fieldset-legend">Oppdraget gjelder</span>
          <select class="select select-sm w-full sm:w-auto" bind:value={omfang}>
            {#each OMFANG as o (o.role)}
              <option value={o.role}>{o.navn} — {o.hjelp.toLowerCase()}</option>
            {/each}
          </select>
        </label>
      {/if}
      <label class="fieldset py-0 sm:col-span-2">
        <span class="fieldset-legend">Melding (valgfri)</span>
        <input class="input input-sm w-full" maxlength="500" bind:value={melding} />
      </label>
      <div class="sm:col-span-2">
        <button class="btn btn-sm btn-primary" disabled={opptatt}>
          {#if opptatt}<span class="loading loading-spinner loading-xs"></span>{/if}
          Send invitasjon
        </button>
      </div>
    </form>
  {:else}
    <p class="text-sm mb-3">Det er byråets administratorer som inviterer klienter.</p>
  {/if}

  {#if invitasjoner.length}
    <ul class="divide-y divide-base-200" aria-label="Klientinvitasjoner">
      {#each invitasjoner as i (i.id)}
        <li class="py-2 flex flex-wrap items-center gap-x-3 gap-y-1">
          <div class="min-w-0 flex-1 basis-48">
            <div class="font-medium">
              {i.navn}
              <span class="badge badge-sm ml-1 {STATUS[i.status][1]}">{STATUS[i.status][0]}</span>
            </div>
            <div class="text-xs opacity-60 break-all">
              {i.orgnr} · {omfangNavn(i.role)} · {i.epost} · invitert av {i.invitert_av} {formatTime(i.created_at)}
            </div>
          </div>
          {#if admin && i.status === "open"}
            <div class="flex gap-2 ml-auto">
              <button
                class="btn btn-sm btn-outline"
                disabled={opptatt}
                onclick={() => utfor(i.id + "/resend", "Invitasjonen er sendt på nytt")}
              >
                Send på nytt
              </button>
              <button class="btn btn-sm btn-outline" disabled={opptatt} onclick={() => trekk(i)}>
                Trekk tilbake
              </button>
            </div>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
</Card>
